#![allow(non_snake_case)]
use super::super::{add_ownership, ownership_details};
use super::*;
use crate::cli_contracts::Fixture;

fn user() -> Identity {
    Identity {
        uid: 501,
        name: "operator".into(),
    }
}
fn admin() -> Identity {
    Identity {
        uid: 0,
        name: "root".into(),
    }
}
fn findings(f: &Fixture, file: &Path) -> Vec<Value> {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, []).unwrap();
    scan(&f.0.data, &user(), |path| {
        Ok(if path == file { admin() } else { user() })
    })
}
#[test]
fn TestDoctorPrintsChownForForeignOwnedState() {
    let f = Fixture::new();
    let file = f.0.plugins.join("roca-vector/state/vector.db.index.lock");
    let owners = findings(&f, &file);
    let want = format!("sudo chown -h operator '{}'", file.display());
    let local = ownership_details(&owners, false);
    assert!(local.contains(&format!("state file owned by root: {}", file.display())));
    assert!(local.contains(&want));
    let mut v = json!({});
    add_ownership(&mut v, &owners, false);
    assert_eq!(
        v["foreign_owned"],
        json!([{"owner":"root","chown":want,"path":file}])
    );
    let support = ownership_details(&owners, true);
    for text in [&want, file.to_str().unwrap(), "root", "operator"] {
        assert!(!support.contains(text));
    }
    assert!(support.contains("state ownership findings: 1"));
    let mut report = json!({});
    add_ownership(&mut report, &owners, true);
    assert_eq!(report, json!({"foreign_owned_count":1}));
}
#[test]
fn TestDoctorReportsOwnershipWhenServiceCannotOpenState() {
    let f = Fixture::new();
    let file = f.0.data.join("vector.db.index.lock");
    let owners = findings(&f, &file);
    let failed = crate::db::open(&f.0, true, false);
    assert!(failed.is_err());
    assert!(
        ownership_details(&owners, false)
            .contains(&format!("sudo chown -h operator '{}'", file.display()))
    );
    assert!(ownership_details(&owners, true).contains("state ownership findings: 1"));
}
#[test]
fn TestCLIRefusesRootOverUserOwnedState() {
    for link in [false, true] {
        let f = Fixture::new();
        let dir = &f.0.data;
        let target = if link {
            let target = f.0.home.join("state");
            fs::rename(dir, &target).unwrap();
            std::os::unix::fs::symlink(&target, dir).unwrap();
            target.canonicalize().unwrap()
        } else {
            dir.clone()
        };
        let owner = |p: &Path| Ok(if p == target { user() } else { admin() });
        let error = guard_with(&f.0, &["init".into()], 0, owner).unwrap_err();
        assert!(error.contains("running as root"));
        assert!(error.contains(dir.to_str().unwrap()));
        guard_with(&f.0, &["--version".into()], 0, owner).unwrap();
        assert!(!dir.join("logs").exists());
    }
}
#[test]
fn TestCLISharedBoundaryGuardsParsingAndReadOnlyInvocations() {
    let f = Fixture::new();
    for (args, refused) in [
        (vec!["init", "--unknown"], true),
        (vec!["query", "--help"], false),
        (vec!["-h"], false),
        (vec![], false),
    ] {
        let args = args.into_iter().map(String::from).collect::<Vec<_>>();
        assert_eq!(guard_with(&f.0, &args, 0, |_| Ok(user())).is_err(), refused);
        assert!(!f.0.data.join("logs").exists());
    }
}
#[test]
fn TestPluginDispatchRefusesRootOverUserState() {
    let f = Fixture::new();
    let args = ["vector".into(), "install".into()];
    let e = guard_with(&f.0, &args, 0, |_| Ok(user())).unwrap_err();
    assert!(e.contains("running as root"));
    assert!(!f.0.data.join("logs").exists());
}
