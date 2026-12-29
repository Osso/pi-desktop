use std::process::{Command, Output};

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_pi-desktop"))
        .args(args)
        .env("PI_DESKTOP_BENCH", "invalid")
        .output()
        .expect("run pi-desktop")
}

#[test]
fn help_prints_usage_and_options_before_startup() {
    let output = run_cli(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let help = String::from_utf8(output.stdout).expect("UTF-8 help text");
    assert!(help.starts_with("usage: pi-desktop "), "{help}");
    let (_, options) = help.split_once("\noptions:\n").expect("options section");
    assert!(options.contains("--help "), "{options}");
    assert!(
        options.contains("--session <machine>:<session-id> "),
        "{options}"
    );
}

#[test]
fn unknown_arguments_exit_with_usage_error() {
    for args in [&["--unknown"][..], &["--help", "--unknown"]] {
        let output = run_cli(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        let error = String::from_utf8(output.stderr).expect("UTF-8 usage error");
        assert!(error.starts_with("usage: pi-desktop "), "{args:?}: {error}");
    }
}
