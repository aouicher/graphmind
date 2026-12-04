//! A checkout with a git history and a built graph, for the memory integration tests.

// Each test crate uses a part of this.
#![allow(dead_code)]

use graphmind_db::builder::{BuildOptions, GraphBuilder};
use graphmind_memory::anchoring::Checkout;
use std::path::PathBuf;
use std::process::Command;

pub struct Project {
    pub _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub db: PathBuf,
    pub cache: PathBuf,
}

impl Project {
    /// A checkout with `files`, committed (when `git`) and built.
    pub fn new(files: &[(&str, &str)], git: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("proj");
        std::fs::create_dir_all(&root).unwrap();
        let p = Project { root, db: dir.path().join("graph.db"), cache: dir.path().join("cache"), _dir: dir };
        for (path, text) in files {
            p.write(path, text);
        }
        if git {
            p.git(&["init", "-q"]);
            p.commit();
        }
        p.build();
        p
    }

    pub fn write(&self, path: &str, text: &str) {
        let full = self.root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    }

    pub fn git(&self, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .env("GIT_CEILING_DIRECTORIES", self._dir.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"])
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    pub fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "c"]);
    }

    pub fn checkout(&self) -> Checkout {
        Checkout::open(&self.root, &self.db)
    }

    pub fn build(&self) {
        std::fs::create_dir_all(&self.cache).unwrap();
        let mut b = GraphBuilder::new(self.db.to_str().unwrap(), self.cache.to_str().unwrap());
        b.build(self.root.to_str().unwrap(), &BuildOptions { full: true, ..Default::default() });
    }
}
