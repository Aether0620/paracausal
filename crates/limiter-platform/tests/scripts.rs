//! Starts and stops scripts, with the test helper in place of AutoHotkey.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use limiter_platform::ahk::{AhkError, Script, ScriptFolder};

#[test]
fn runs_only_scripts_from_the_folder() {
    let helper = Path::new(env!("CARGO_BIN_EXE_limiter-platform-test-helper"));
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("scripts");
    let mut scripts = ScriptFolder::new(folder.clone()).unwrap();
    // A name that a shell would take apart.
    let name = "a & b %PATH% ^.ahk";
    std::fs::write(folder.join(name), "").unwrap();
    std::fs::write(folder.join("notes.txt"), "").unwrap();
    std::fs::write(dir.path().join("outside.ahk"), "").unwrap();
    let listed = |running| {
        vec![Script {
            name: name.into(),
            running,
        }]
    };
    assert_eq!(scripts.list().unwrap(), listed(false));

    for bad in ["../outside.ahk", "..\\outside.ahk", "notes.txt", ""] {
        let result = scripts.start_with(bad, helper);
        assert!(matches!(result, Err(AhkError::NotFound(_))), "{bad}");
    }
    assert!(matches!(scripts.stop(name), Err(AhkError::NotRunning(_))));

    scripts.start_with(name, helper).unwrap();
    let path = folder.join(name);
    let ran = folder.join(format!("{name}.ran"));
    let start = Instant::now();
    while std::fs::read_to_string(&ran).unwrap_or_default() != path.to_str().unwrap() {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(scripts.list().unwrap(), listed(true));
    let again = scripts.start_with(name, helper);
    assert!(matches!(again, Err(AhkError::AlreadyRunning(_))));
    scripts.stop(name).unwrap();
    assert_eq!(scripts.list().unwrap(), listed(false));
}
