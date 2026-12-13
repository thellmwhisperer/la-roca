use super::*;
use setup::*;
#[test]
fn install_arguments() {
    let state = env::current_dir().unwrap().join(".scratch/state");
    let dir = Directories::resolve("data/roca.db", state.to_str().unwrap()).unwrap();
    install(&dir, "data/roca.db", MODEL, false, |r| {
        assert_eq!(r.exe, env::current_exe().unwrap());
        assert_eq!(r.state, state);
        assert_eq!(
            r.args,
            [
                "--state-dir",
                state.to_str().unwrap(),
                "--db-path",
                "data/roca.db",
                "_worker",
                "--model",
                MODEL
            ]
        );
        Ok(false)
    })
    .unwrap();
}
