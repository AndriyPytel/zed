use super::store::SavedRun;
use crate::scope::Key;
use std::path::Path;

/// Decides when saved Apex files deploy and the tests rerun. The panel performs the deploy and the run.
pub struct Watcher {
    pub run: SavedRun,
    deploying: bool,
    pending: Vec<Key>,
}

/// The metadata key of an Apex class or trigger file inside the project, else `None`.
pub fn apex_key(root: &Path, path: &Path) -> Option<Key> {
    path.strip_prefix(root).ok()?;
    let type_name = match path.extension()?.to_str()? {
        "cls" => "ApexClass",
        "trigger" => "ApexTrigger",
        _ => return None,
    };
    Some((type_name.to_string(), path.file_stem()?.to_str()?.to_string()))
}

impl Watcher {
    pub fn new(run: SavedRun) -> Self {
        Self { run, deploying: false, pending: Vec::new() }
    }

    /// The keys to deploy now; `None` when the file is ignored or the save waits for the current cycle.
    pub fn save(&mut self, root: &Path, path: &Path, run_active: bool) -> Option<Vec<Key>> {
        let key = apex_key(root, path)?;
        if !self.pending.contains(&key) {
            self.pending.push(key);
        }
        self.next(run_active)
    }

    /// Takes the saves that waited, once no deploy and no test run is active.
    pub fn next(&mut self, run_active: bool) -> Option<Vec<Key>> {
        if self.deploying || run_active || self.pending.is_empty() {
            return None;
        }
        self.deploying = true;
        Some(std::mem::take(&mut self.pending))
    }

    /// Whether the tests rerun: only after a deploy that succeeded.
    pub fn deployed(&mut self, success: bool) -> bool {
        self.deploying = false;
        success
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watcher() -> Watcher {
        Watcher::new(SavedRun::ad_hoc(vec!["AccountTest".into()], false))
    }

    fn key(type_name: &str, name: &str) -> Key {
        (type_name.to_string(), name.to_string())
    }

    #[test]
    fn only_apex_files_in_the_project_trigger() {
        let root = Path::new("/p");
        let mut watcher = watcher();
        assert_eq!(watcher.save(root, Path::new("/p/classes/Other.cls-meta.xml"), false), None);
        assert_eq!(watcher.save(root, Path::new("/p/lwc/a/a.js"), false), None);
        assert_eq!(watcher.save(root, Path::new("/elsewhere/Other.cls"), false), None);
        assert_eq!(watcher.save(root, Path::new("/p/classes/Other.cls"), false), Some(vec![key("ApexClass", "Other")]));
    }

    #[test]
    fn triggers_deploy_as_apex_triggers() {
        let mut watcher = watcher();
        assert_eq!(watcher.save(Path::new("/p"), Path::new("/p/triggers/T.trigger"), false), Some(vec![key("ApexTrigger", "T")]));
    }

    #[test]
    fn a_failed_deploy_does_not_rerun_the_tests() {
        let mut watcher = watcher();
        watcher.save(Path::new("/p"), Path::new("/p/A.cls"), false);
        assert!(!watcher.deployed(false));
        assert!(watcher.save(Path::new("/p"), Path::new("/p/A.cls"), false).is_some());
        assert!(watcher.deployed(true));
    }

    #[test]
    fn saves_during_a_deploy_wait_and_merge() {
        let root = Path::new("/p");
        let mut watcher = watcher();
        assert!(watcher.save(root, Path::new("/p/A.cls"), false).is_some());
        assert_eq!(watcher.save(root, Path::new("/p/B.cls"), false), None);
        assert_eq!(watcher.save(root, Path::new("/p/B.cls"), false), None);
        watcher.deployed(true);
        assert_eq!(watcher.next(true), None);
        assert_eq!(watcher.next(false), Some(vec![key("ApexClass", "B")]));
    }

    #[test]
    fn a_save_during_a_test_run_starts_nothing_until_it_ends() {
        let root = Path::new("/p");
        let mut watcher = watcher();
        assert_eq!(watcher.save(root, Path::new("/p/A.cls"), true), None);
        assert_eq!(watcher.next(true), None);
        assert_eq!(watcher.next(false), Some(vec![key("ApexClass", "A")]));
        assert_eq!(watcher.next(false), None);
    }
}
