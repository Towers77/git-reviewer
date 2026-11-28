use crate::git::{
    Diff, DiffSource, GitError,
    status::{Merge, Status},
};

use super::Git;
use std::path::Path;

#[derive(Clone)]
pub struct Worktree {
    git: Git,
    head: String,
    branch: Option<String>,
    is_main: bool,
    /// Last known status, for the sidebar badges. `None` until loaded, or if
    /// `git status` failed.
    cached_status: Option<Status>,
}
impl Worktree {
    fn new(git: Git, head: String, branch: Option<String>, is_main: bool) -> Self {
        Worktree {
            git,
            head,
            branch,
            is_main,
            cached_status: None,
        }
    }

    pub fn cached_status(&self) -> Option<&Status> {
        self.cached_status.as_ref()
    }

    pub fn set_cached_status(&mut self, status: Option<Status>) {
        self.cached_status = status;
    }

    /// Runs `git status` and caches the result (a failure clears the cache).
    pub(super) fn refresh_cached_status(&mut self) {
        self.cached_status = self.status().ok();
    }

    pub fn path(&self) -> &Path {
        self.git.dir()
    }

    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    pub fn head(&self) -> &str {
        &self.head
    }

    pub fn is_main(&self) -> bool {
        self.is_main
    }

    fn parse_block(block: &str, is_main: bool) -> Option<Worktree> {
        let mut path = None;
        let mut head = None;
        let mut branch = None;

        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                path = Some(p);
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                head = Some(h.to_string());
            } else if let Some(b) = line.strip_prefix("branch ") {
                branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            }
        }

        Some(Worktree::new(Git::new(path?), head?, branch, is_main))
    }

    pub(super) fn parse_list(output: &str) -> Vec<Worktree> {
        let mut worktrees = Vec::new();
        let blocks = output.split("\n\n");

        for (i, block) in blocks.enumerate() {
            if let Some(worktree) = Worktree::parse_block(block, i == 0) {
                worktrees.push(worktree);
            }
        }
        worktrees
    }

    pub fn status(&self) -> Result<Status, GitError> {
        // --ahead-behind: a `status.aheadBehind=false` config would otherwise drop
        // `branch.ab`, which would read as "upstream gone" on every branch.
        // --no-optional-locks: don't take index.lock just to refresh stat info,
        // so background refreshes never collide with the user's own git commands.
        // --untracked-files=all: list every untracked file (like VS Code). By default
        // git folds a wholly untracked folder into one `dir/` entry, which has no file
        // name to show and no content to diff.
        let output = self.git.run(&[
            "--no-optional-locks",
            "status",
            "--porcelain=2",
            "--branch",
            "--ahead-behind",
            "--untracked-files=all",
            "-z",
        ])?;
        Ok(Status::parse(&output))
    }

    /// `status`, plus the merge in progress, if any: for the selected worktree, whose
    /// commit box and header show it. (The sidebar's statuses skip it: one more git
    /// call per worktree on every rescan.)
    pub fn status_with_merge(&self) -> Result<Status, GitError> {
        let mut status = self.status()?;
        status.merge = self.merge()?;
        Ok(status)
    }

    /// The merge in progress, read from git's own files: there's one while `MERGE_HEAD`
    /// exists. A worktree's are in its own folder inside the main `.git`, so git is
    /// asked where they are; it gives a path relative to the worktree, or absolute.
    fn merge(&self) -> Result<Option<Merge>, GitError> {
        let output = self.git.run(&[
            "rev-parse",
            "--git-path",
            "MERGE_HEAD",
            "--git-path",
            "MERGE_MSG",
        ])?;
        let mut paths = output.lines().map(|path| self.path().join(path));
        let (Some(head_path), Some(message_path)) = (paths.next(), paths.next()) else {
            return Err(GitError::CommandFailed(format!(
                "Failed to read where the merge files are from: {output}"
            )));
        };

        let head = match std::fs::read_to_string(head_path) {
            Ok(head) => head,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let message = match std::fs::read_to_string(message_path) {
            Ok(message) => message,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err.into()),
        };
        Ok(Some(Merge::new(&head, &message)))
    }

    /// Stops the merge in progress and puts the worktree back as it was before it.
    pub fn abort_merge(&self) -> Result<(), GitError> {
        self.git.run(&["merge", "--abort"])?;
        Ok(())
    }

    /// The file's diff as the whole file with the changes inline. git is asked for so
    /// much context that one hunk spans the file (a file over a million lines would come
    /// back as a few hunks, which still parse; only the gaps between them go missing).
    pub fn diff(&self, path: &str, source: DiffSource) -> Result<Diff, GitError> {
        const WHOLE_FILE: &str = "--unified=1000000";
        Ok(match source {
            DiffSource::Staged => Diff::parse(
                &self
                    .git
                    .run(&["diff", "--cached", WHOLE_FILE, "--", path])?,
            ),
            DiffSource::Unstaged => Diff::parse(&self.git.run(&["diff", WHOLE_FILE, "--", path])?),
            DiffSource::Untracked => Diff::from_new_file(&std::fs::read(self.path().join(path))?),
            // git's own diff of a conflicted file is a combined diff (`diff --cc`) of
            // both sides against the file; what's useful is the file itself, as VS Code
            // opens it. Deleted on both sides, or by hand while resolving, it's empty.
            DiffSource::Conflicted => match std::fs::read(self.path().join(path)) {
                Ok(content) => Diff::from_conflicted_file(&content),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    Diff::from_conflicted_file(&[])
                }
                Err(err) => return Err(err.into()),
            },
        })
    }

    /// Which of these conflicted files still have a conflict in them (a `<<<<<<<`
    /// marker), to ask before marking them resolved, like VS Code.
    pub fn files_with_conflicts(&self, paths: &[String]) -> Result<Vec<String>, GitError> {
        let mut unresolved = Vec::new();
        for path in paths {
            if self.diff(path, DiffSource::Conflicted)?.has_conflicts() {
                unresolved.push(path.clone());
            }
        }
        Ok(unresolved)
    }

    /// Stages a file. For a conflicted file, that marks it resolved, as it is on disk
    /// (and if it's gone from disk, resolved as deleted).
    pub fn stage(&self, path: &str) -> Result<(), GitError> {
        self.stage_paths(&[path.to_string()])
    }

    /// Stages exactly these files, deletions included. Not `git add -A`, which would
    /// also mark every conflicted file resolved, markers and all.
    pub fn stage_paths(&self, paths: &[String]) -> Result<(), GitError> {
        // In batches, to stay well under the OS's command-line length limit.
        for batch in paths.chunks(100) {
            let mut args = vec!["add", "--"];
            args.extend(batch.iter().map(String::as_str));
            self.git.run(&args)?;
        }
        Ok(())
    }

    pub fn unstage(&self, path: &str) -> Result<(), GitError> {
        self.unstage_pathspec(path)
    }

    /// Throws away the unstaged changes of exactly these files, given as
    /// `(path, is_untracked)`, like VS Code's "Discard Changes":
    /// - tracked files go back to their staged (or, if nothing is staged, committed)
    ///   version; staged changes are kept;
    /// - untracked files are deleted by `git clean`, which, unlike a plain delete,
    ///   never touches nested repos or worktrees.
    ///
    /// Only the listed paths are touched, never "everything": a file that appeared after
    /// the user confirmed isn't part of what they agreed to lose.
    pub fn discard(&self, files: &[(String, bool)]) -> Result<(), GitError> {
        let (untracked, tracked): (Vec<_>, Vec<_>) =
            files.iter().partition(|(_, untracked)| *untracked);

        // In batches, to stay well under the OS's command-line length limit.
        for batch in tracked.chunks(100) {
            let mut args = vec!["restore", "--"];
            args.extend(batch.iter().map(|(path, _)| path.as_str()));
            self.git.run(&args)?;
        }
        for batch in untracked.chunks(100) {
            let mut args = vec!["clean", "-f", "-d", "-q", "--"];
            args.extend(batch.iter().map(|(path, _)| path.as_str()));
            self.git.run(&args)?;
        }
        Ok(())
    }

    pub fn unstage_all(&self) -> Result<(), GitError> {
        self.unstage_pathspec(".")
    }

    /// `git restore --staged` needs HEAD to restore from, so in a repo with no commits
    /// yet it fails; there, unstaging means dropping the paths from the index.
    /// `-f` is needed for files edited after staging (git refuses otherwise); with
    /// `--cached` it never touches the working tree, it only drops the staged copy —
    /// the same thing `restore --staged` does when there is a HEAD.
    fn unstage_pathspec(&self, pathspec: &str) -> Result<(), GitError> {
        let has_head = self
            .git
            .run(&["rev-parse", "--verify", "--quiet", "HEAD"])
            .is_ok();

        if has_head {
            self.git.run(&["restore", "--staged", "--", pathspec])?;
        } else {
            self.git
                .run(&["rm", "--cached", "-r", "-f", "--quiet", "--", pathspec])?;
        }
        Ok(())
    }

    pub fn commit(&self, message: &str) -> Result<(), GitError> {
        self.git.run(&["commit", "-m", message])?;
        Ok(())
    }

    pub fn pull(&self) -> Result<(), GitError> {
        self.git.run(&["pull"])?;
        Ok(())
    }

    pub fn push(&self) -> Result<(), GitError> {
        self.git.run(&["push"])?;
        Ok(())
    }

    pub fn sync(&self) -> Result<(), GitError> {
        self.pull()?;
        self.push()
    }

    pub fn publish(&self) -> Result<(), GitError> {
        self.git.run(&["push", "-u", "origin", "HEAD"])?;
        Ok(())
    }

    pub fn ahead_behind(&self, base: &str) -> Result<(usize, usize), GitError> {
        let output = self.git.run(&[
            "rev-list",
            "--left-right",
            "--count",
            &format!("HEAD...{base}"),
        ])?;

        Worktree::parse_counts(&output).ok_or_else(|| {
            GitError::CommandFailed(format!(
                "Failed to parse ahead/behind counts from output: {output}",
            ))
        })
    }

    fn parse_counts(output: &str) -> Option<(usize, usize)> {
        let parts: Vec<&str> = output.split_whitespace().collect();

        let ahead = parts.first()?.parse::<usize>().ok()?;
        let behind = parts.get(1)?.parse::<usize>().ok()?;
        Some((ahead, behind))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_main_and_one_worktree() {
        let output = "worktree /path/to/main\n\
                            HEAD abcdef1234567890\n\
                            branch refs/heads/main\n\
                            \n\
                            worktree /path/to/feature\n\
                            HEAD 1234567890abcdef\n\
                            branch refs/heads/feature\n\n";
        let worktrees = Worktree::parse_list(output);

        assert_eq!(worktrees.len(), 2);

        let main_worktree = &worktrees[0];
        assert_eq!(main_worktree.path(), Path::new("/path/to/main"));
        assert_eq!(main_worktree.head(), "abcdef1234567890");
        assert_eq!(main_worktree.branch(), Some("main"));
        assert!(main_worktree.is_main());

        let feature_worktree = &worktrees[1];
        assert_eq!(feature_worktree.path(), Path::new("/path/to/feature"));
        assert_eq!(feature_worktree.head(), "1234567890abcdef");
        assert_eq!(feature_worktree.branch(), Some("feature"));
        assert!(!feature_worktree.is_main());
    }

    #[test]
    fn test_detached_worktree() {
        let output = "worktree /path/to/main\n\
                            HEAD abcdef1234567890\n\
                            branch refs/heads/main\n\
                            \n\
                            worktree /path/to/detached\n\
                            HEAD 1234567890abcdef\n\
                            detached\n\n";
        let worktrees = Worktree::parse_list(output);

        assert_eq!(worktrees.len(), 2);

        let detached_worktree = &worktrees[1];
        assert_eq!(detached_worktree.path(), Path::new("/path/to/detached"));
        assert_eq!(detached_worktree.head(), "1234567890abcdef");
        assert_eq!(detached_worktree.branch(), None);
        assert!(!detached_worktree.is_main());
    }

    #[test]
    fn test_empty_output() {
        let output = "";
        let worktrees = Worktree::parse_list(output);
        assert!(worktrees.is_empty());
    }

    #[test]
    fn test_path_with_spaces() {
        let output = "worktree /path/to/main\n\
                            HEAD abcdef1234567890\n\
                            branch refs/heads/main\n\
                            \n\
                            worktree /path/to/feature with spaces\n\
                            HEAD 1234567890abcdef\n\
                            branch refs/heads/feature\n\n";
        let worktrees = Worktree::parse_list(output);

        assert_eq!(worktrees.len(), 2);

        let feature_worktree = &worktrees[1];
        assert_eq!(
            feature_worktree.path(),
            Path::new("/path/to/feature with spaces")
        );
        assert_eq!(feature_worktree.head(), "1234567890abcdef");
        assert_eq!(feature_worktree.branch(), Some("feature"));
        assert!(!feature_worktree.is_main());
    }

    #[test]
    fn test_parse_counts() {
        let output = "1\t1\n";
        let counts = Worktree::parse_counts(output);
        assert_eq!(counts, Some((1, 1)));

        let output = "";
        let counts = Worktree::parse_counts(output);
        assert_eq!(counts, None);
    }
}
