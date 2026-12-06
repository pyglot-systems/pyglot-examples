use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("grammars-self-analysis")
        .join(name)
}

#[test]
fn grammar_self_cli_prints_a_preview_and_never_writes_inputs() {
    let grammar_path = fixture("rename-source.pyglot");
    let lexer_path = fixture("rename-source.lex");
    let grammar_before = fs::read_to_string(&grammar_path).unwrap();
    let lexer_before = fs::read_to_string(&lexer_path).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_pyglot-lab"))
        .args([
            "grammar-self",
            "rename",
            grammar_path.to_str().unwrap(),
            lexer_path.to_str().unwrap(),
            "Named",
            "Identifier",
            "--preview",
        ])
        .output()
        .expect("run pyglot-lab grammar-self rename");

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "# untouched λ comment\naxiom Unit\nterminal ID\nUnit = \"x\" | Identifier\nIdentifier = ID\n"
    );
    assert_eq!(fs::read_to_string(&grammar_path).unwrap(), grammar_before);
    assert_eq!(fs::read_to_string(&lexer_path).unwrap(), lexer_before);
}
