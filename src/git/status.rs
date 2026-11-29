#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    // Staged changes
    Added,
    Renamed,
    Copied,
    // Unstaged changes
    Untracked,
    // Both staged and unstaged changes
    Modified,
    Deleted,
    TypeChanged,
}
impl ChangeKind {
    fn from_code(code: char) -> Option<ChangeKind> {
        match code {
            'A' => Some(ChangeKind::Added),
            'R' => Some(ChangeKind::Renamed),
            'C' => Some(ChangeKind::Copied),
            'M' => Some(ChangeKind::Modified),
            'D' => Some(ChangeKind::Deleted),
            'T' => Some(ChangeKind::TypeChanged),
            _ => None,
        }
    }

    pub fn to_code(self) -> char {
        match self {
            ChangeKind::Added => 'A',
            ChangeKind::Renamed => 'R',
            ChangeKind::Copied => 'C',
            ChangeKind::Modified => 'M',
            ChangeKind::Deleted => 'D',
            ChangeKind::TypeChanged => 'T',
            ChangeKind::Untracked => 'U',
        }
    }
}

/// A file git couldn't merge (a `u` line of `git status`), by what each side did to it.
/// "Us" is the branch checked out here (HEAD), "them" the one being merged in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    BothModified,
    BothAdded,
    BothDeleted,
    AddedByUs,
    AddedByThem,
    DeletedByUs,
    DeletedByThem,
}
impl Conflict {
    /// From the `u` line's XY: what each side did, `U` meaning "changed".
    fn from_codes(xy: &str) -> Option<Conflict> {
        match xy {
            "UU" => Some(Conflict::BothModified),
            "AA" => Some(Conflict::BothAdded),
            "DD" => Some(Conflict::BothDeleted),
            "AU" => Some(Conflict::AddedByUs),
            "UA" => Some(Conflict::AddedByThem),
            "DU" => Some(Conflict::DeletedByUs),
            "UD" => Some(Conflict::DeletedByThem),
            _ => None,
        }
    }

    /// What each side did to the file, for the diff header, unless both edited it (the
    /// usual conflict, which says nothing more).
    pub fn describe(self) -> Option<&'static str> {
        match self {
            Conflict::BothModified => None,
            Conflict::BothAdded => Some("Added on both sides"),
            Conflict::BothDeleted => Some("Deleted on both sides"),
            Conflict::AddedByUs => Some("Added by us"),
            Conflict::AddedByThem => Some("Added by them"),
            Conflict::DeletedByUs => Some("Deleted by us"),
            Conflict::DeletedByThem => Some("Deleted by them"),
        }
    }
}

/// A merge in progress: git stopped before committing it, on conflicts (or with
/// `--no-commit`), and will make the merge commit at the next commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// The commit being merged in (`MERGE_HEAD`).
    pub head: String,
    /// What's being merged in, for "Merging …": the branch, tag or commit git's
    /// message names, else the commit's short hash.
    pub name: String,
    /// git's message for the merge commit (`MERGE_MSG`), without its `#` comment lines
    /// (the list of conflicts): a commit made with `-m` would keep them.
    pub message: String,
}

impl Merge {
    /// From `MERGE_HEAD`'s commit and `MERGE_MSG`'s text (empty if there's none).
    pub(super) fn new(head: &str, merge_msg: &str) -> Merge {
        let head = head.trim().to_string();
        // "Merge branch 'feature' into main", "Merge remote-tracking branch
        // 'origin/x'", "Merge tag 'v1.0'", "Merge commit 'abc123'"...
        let name = merge_msg
            .lines()
            .next()
            .and_then(|first| first.split('\'').nth(1))
            .filter(|name| !name.is_empty())
            .map_or_else(|| head.chars().take(7).collect(), String::from);
        let message = merge_msg
            .lines()
            .filter(|line| !line.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();
        Merge {
            head,
            name,
            message,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub name: String,
    pub counts: Option<(usize, usize)>, // (ahead, behind)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub branch: Option<String>,
    pub files: Vec<FileEntry>,
    pub upstream: Option<Upstream>,
    /// The merge in progress. Only read for the selected worktree (see
    /// `Worktree::status_with_merge`): `None` in the sidebar's statuses.
    pub merge: Option<Merge>,
}
impl Status {
    /// Number of entries across the merge, staged and unstaged groups, like VS Code's
    /// badge: a file with both staged and unstaged changes counts twice.
    pub fn change_count(&self) -> usize {
        self.files
            .iter()
            .map(|file| {
                file.conflict.is_some() as usize
                    + file.staged.is_some() as usize
                    + file.unstaged.is_some() as usize
            })
            .sum()
    }

    /// How many files have merge conflicts left to resolve.
    pub fn conflict_count(&self) -> usize {
        self.files
            .iter()
            .filter(|file| file.conflict.is_some())
            .count()
    }

    /// The branch tracks an upstream that no longer exists on the remote
    /// (git prints `branch.upstream` but no `branch.ab`).
    pub fn is_upstream_gone(&self) -> bool {
        self.upstream.as_ref().is_some_and(|u| u.counts.is_none())
    }

    pub(super) fn parse(output: &str) -> Status {
        let mut lines = output.split('\0');

        let mut branch = None;
        let mut files = Vec::new();
        let mut upstream = None;

        while let Some(line) = lines.next() {
            match line.split_once(' ') {
                Some(("#", header)) => match header.split_once(' ') {
                    Some(("branch.head", "(detached)")) => branch = None,
                    Some(("branch.head", name)) => branch = Some(name.to_string()),
                    Some(("branch.upstream", name)) => {
                        upstream = Some(Upstream {
                            name: name.to_string(),
                            counts: None,
                        })
                    }
                    Some(("branch.ab", counts)) => {
                        if let Some(u) = upstream.as_mut() {
                            u.counts = Status::parse_upstream_ab(counts);
                        }
                    }
                    _ => {} // branch.oid, or headers we don't use
                },
                Some(("1", rest)) => {
                    if let Some(file_entry) = Status::parse_file_entry(rest, false) {
                        files.push(file_entry);
                    }
                }
                Some(("2", rest)) => {
                    if let Some(file_entry) = Status::parse_file_entry(rest, true) {
                        files.push(FileEntry {
                            old_path: lines.next().map(|s| s.to_string()),
                            ..file_entry
                        });
                    }
                }
                Some(("u", rest)) => {
                    if let Some(file_entry) = Status::parse_conflict_entry(rest) {
                        files.push(file_entry);
                    }
                }
                Some(("?", path)) => files.push(FileEntry {
                    path: path.to_string(),
                    old_path: None,
                    staged: None,
                    unstaged: Some(ChangeKind::Untracked),
                    conflict: None,
                }),
                _ => {} // the empty last piece, anything unknown
            }
        }

        Status {
            branch,
            files,
            upstream,
            merge: None,
        }
    }

    fn parse_upstream_ab(value: &str) -> Option<(usize, usize)> {
        let (ahead, behind) = value.split_once(' ')?;
        let ahead = ahead.strip_prefix('+')?.parse::<usize>().ok()?;
        let behind = behind.strip_prefix('-')?.parse::<usize>().ok()?;
        Some((ahead, behind))
    }

    fn parse_file_entry(value: &str, is_renamed: bool) -> Option<FileEntry> {
        let mut parts = value.splitn(if is_renamed { 9 } else { 8 }, ' ');
        let xy = parts.next()?;

        let path = parts.last()?.to_string();
        let old_path = None;
        let staged = ChangeKind::from_code(xy.chars().next()?);
        let unstaged = ChangeKind::from_code(xy.chars().nth(1)?);

        Some(FileEntry {
            path,
            old_path,
            staged,
            unstaged,
            conflict: None,
        })
    }

    /// `<XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>`: the path is the tenth
    /// field, and may itself hold spaces.
    fn parse_conflict_entry(value: &str) -> Option<FileEntry> {
        let mut parts = value.splitn(10, ' ');
        let conflict = Conflict::from_codes(parts.next()?)?;
        let path = parts.nth(8)?.to_string();

        Some(FileEntry {
            path,
            old_path: None,
            staged: None,
            unstaged: None,
            conflict: Some(conflict),
        })
    }
}

/// A file with changes. A conflicted file is in neither side of the index (git keeps
/// each side's version apart until it's resolved), so it has `conflict` and nothing
/// staged or unstaged; any other file has no `conflict`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub old_path: Option<String>,
    pub staged: Option<ChangeKind>,
    pub unstaged: Option<ChangeKind>,
    pub conflict: Option<Conflict>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_change_kind_from_code() {
        assert_eq!(ChangeKind::from_code('A'), Some(ChangeKind::Added));
        assert_eq!(ChangeKind::from_code('R'), Some(ChangeKind::Renamed));
        assert_eq!(ChangeKind::from_code('C'), Some(ChangeKind::Copied));
        assert_eq!(ChangeKind::from_code('M'), Some(ChangeKind::Modified));
        assert_eq!(ChangeKind::from_code('D'), Some(ChangeKind::Deleted));
        assert_eq!(ChangeKind::from_code('T'), Some(ChangeKind::TypeChanged));
        assert_eq!(ChangeKind::from_code('U'), None);
        assert_eq!(ChangeKind::from_code('.'), None);
    }

    #[test]
    fn test_parse() {
        let output = "# branch.oid f446061e...\0\
                            # branch.head main\0\
                            # branch.upstream origin/main\0\
                            # branch.ab +2 -1\0\
                            1 MM N... 100644 100644 100644 7898192... 93829c7... app.rs\0\
                            1 .D N... 100644 100644 000000 4bcfe98... 4bcfe98... gone.rs\0\
                            1 .M N... 100644 100644 100644 f2ad6c7... f2ad6c7... lib.rs\0\
                            2 R. N... 100644 100644 100644 6178079... 6178079... R100 new_name.rs\0\
                            old_name.rs\0\
                            ? notes todo.txt\0";

        let status = Status::parse(output);

        assert_eq!(status.branch, Some("main".to_string()));
        assert_eq!(
            status.upstream,
            Some(Upstream {
                name: "origin/main".to_string(),
                counts: Some((2, 1)),
            })
        );
        assert_eq!(status.files.len(), 5);

        assert_eq!(status.files[0].path, "app.rs");
        assert_eq!(status.files[0].staged, Some(ChangeKind::Modified));
        assert_eq!(status.files[0].unstaged, Some(ChangeKind::Modified));
        assert_eq!(status.files[0].old_path, None);

        assert_eq!(status.files[1].path, "gone.rs");
        assert_eq!(status.files[1].staged, None);
        assert_eq!(status.files[1].unstaged, Some(ChangeKind::Deleted));
        assert_eq!(status.files[1].old_path, None);

        assert_eq!(status.files[2].path, "lib.rs");
        assert_eq!(status.files[2].staged, None);
        assert_eq!(status.files[2].unstaged, Some(ChangeKind::Modified));
        assert_eq!(status.files[2].old_path, None);

        assert_eq!(status.files[3].path, "new_name.rs");
        assert_eq!(status.files[3].staged, Some(ChangeKind::Renamed));
        assert_eq!(status.files[3].unstaged, None);
        assert_eq!(status.files[3].old_path, Some("old_name.rs".to_string()));

        assert_eq!(status.files[4].path, "notes todo.txt");
        assert_eq!(status.files[4].staged, None);
        assert_eq!(status.files[4].unstaged, Some(ChangeKind::Untracked));
        assert_eq!(status.files[4].old_path, None);

        // app.rs is MM, so it counts once per group: 2 + 1 + 1 + 1 + 1
        assert_eq!(status.change_count(), 6);
        assert!(!status.is_upstream_gone());
    }

    /// `Worktree::status` asks for `--untracked-files=all`, so files inside an untracked
    /// folder come one per entry, with their full path, not folded into `dist/`.
    #[test]
    fn test_parse_files_in_untracked_folders() {
        let output = "# branch.oid f446061e...\0\
                            # branch.head main\0\
                            ? dist/bundle.min.js\0\
                            ? web/App.tsx\0\
                            ? web/components/Button.tsx\0";

        let status = Status::parse(output);

        let paths: Vec<&str> = status.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "dist/bundle.min.js",
                "web/App.tsx",
                "web/components/Button.tsx"
            ]
        );
        for file in &status.files {
            assert_eq!(file.staged, None);
            assert_eq!(file.unstaged, Some(ChangeKind::Untracked));
            assert_eq!(file.old_path, None);
        }
        assert_eq!(status.change_count(), 3);
    }

    /// Lines as git 2.54 prints them mid-merge: a file that merged cleanly is staged, the
    /// conflicted ones are `u` lines.
    #[test]
    fn test_parse_conflicts() {
        let output = "# branch.oid 1b6e9fb...\0\
                            # branch.head main\0\
                            1 M. N... 100644 100644 100644 587be6b... b77b4eb... clean.txt\0\
                            u AA N... 000000 100644 100644 100644 0000000... a3da8e3... df5ead0... aa.txt\0\
                            u UU N... 100644 100644 100644 100644 de98044... 85cb8e3... 8948000... src/both edited.txt\0\
                            u DU N... 100644 000000 100644 100644 2fa992c... 0000000... fce5ca5... du.txt\0\
                            u UD N... 100644 100644 000000 100644 2fa992c... 9f88999... 0000000... ud.txt\0\
                            u DD N... 100644 000000 000000 000000 2fa992c... 0000000... 0000000... dd.txt\0\
                            u AU N... 000000 100644 000000 100644 0000000... 2fa992c... 0000000... au.txt\0\
                            u UA N... 000000 000000 100644 100644 0000000... 0000000... 2fa992c... ua.txt\0";

        let status = Status::parse(output);

        let conflicts: Vec<(&str, Conflict)> = status
            .files
            .iter()
            .filter_map(|file| Some((file.path.as_str(), file.conflict?)))
            .collect();
        assert_eq!(
            conflicts,
            [
                ("aa.txt", Conflict::BothAdded),
                ("src/both edited.txt", Conflict::BothModified),
                ("du.txt", Conflict::DeletedByUs),
                ("ud.txt", Conflict::DeletedByThem),
                ("dd.txt", Conflict::BothDeleted),
                ("au.txt", Conflict::AddedByUs),
                ("ua.txt", Conflict::AddedByThem),
            ]
        );
        // Conflicted files are on neither side of the index.
        for file in &status.files[1..] {
            assert_eq!((file.staged, file.unstaged), (None, None));
        }
        assert_eq!(status.files[0].staged, Some(ChangeKind::Modified));
        assert_eq!(status.files[0].conflict, None);
        assert_eq!(status.conflict_count(), 7);
        assert_eq!(status.change_count(), 8);
    }

    #[test]
    fn test_merge_from_its_message() {
        let merge_msg = "Merge branch 'demo/conflicts-theirs' into demo/conflicts\n\
                         \n\
                         # Conflicts:\n\
                         #\tpoem.txt\n\
                         #\tsrc/merge.rs\n";
        let merge = Merge::new("625d1a627b0454ed7f0be871907a74a5cb28c648\n", merge_msg);

        assert_eq!(merge.head, "625d1a627b0454ed7f0be871907a74a5cb28c648");
        assert_eq!(merge.name, "demo/conflicts-theirs");
        assert_eq!(
            merge.message,
            "Merge branch 'demo/conflicts-theirs' into demo/conflicts"
        );

        let remote = Merge::new("abc", "Merge remote-tracking branch 'origin/main'\n");
        assert_eq!(remote.name, "origin/main");

        // No message to read a name from: the commit's short hash.
        let bare = Merge::new("625d1a627b0454ed\n", "");
        assert_eq!(bare.name, "625d1a6");
        assert_eq!(bare.message, "");
    }

    #[test]
    fn test_parse_no_upstream() {
        let output = "# branch.oid f446061e...\0\
                            # branch.head feat/new\0";

        let status = Status::parse(output);

        assert_eq!(status.branch, Some("feat/new".to_string()));
        assert_eq!(status.upstream, None);
        assert!(!status.is_upstream_gone());
        assert_eq!(status.change_count(), 0);
    }

    #[test]
    fn test_parse_upstream_gone() {
        let output = "# branch.oid f446061e...\0\
                            # branch.head fix/login\0\
                            # branch.upstream origin/fix/login\0";

        let status = Status::parse(output);

        assert_eq!(status.branch, Some("fix/login".to_string()));
        assert_eq!(
            status.upstream,
            Some(Upstream {
                name: "origin/fix/login".to_string(),
                counts: None,
            })
        );
        assert!(status.is_upstream_gone());
    }

    #[test]
    fn test_parse_detached_head() {
        let output = "# branch.oid f446061e...\0\
                            # branch.head (detached)\0";

        let status = Status::parse(output);

        assert_eq!(status.branch, None);
    }

    #[test]
    fn test_parse_new_repo_no_commits() {
        let output = "# branch.oid (initial)\0\
                            # branch.head main\0";

        let status = Status::parse(output);

        assert_eq!(status.branch, Some("main".to_string()));
    }
}
