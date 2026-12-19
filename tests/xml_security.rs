use std::fs;
use std::net::TcpListener;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rxidel::dom::{
    parse_xml_document, InputFormat, MAX_XML_INPUT_BYTES,
};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rxidel")
}

fn run(args: &[&str]) -> Output {
    let child = Command::new(bin())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("XIDEL_OPTIONS")
        .spawn()
        .expect("spawn rxidel");
    child.wait_with_output().expect("wait for rxidel")
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n")
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "rxidel-xml-security-{}-{}-{}",
        tag,
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn external_entities_and_external_dtds_are_rejected_without_leaking_files() {
    let dir = tmp_dir("xxe");
    let secret_path = dir.join("secret.txt");
    let secret = "RXIDEL-XXE-SECRET-7d48c8";
    fs::write(&secret_path, secret).expect("write secret");
    let file_url = url::Url::from_file_path(&secret_path)
        .expect("file URL")
        .to_string();
    let xxe = format!(
        r#"<!DOCTYPE root [<!ENTITY xxe SYSTEM "{}">]><root>&xxe;</root>"#,
        file_url
    );
    for format in ["xml-strict", "xml"] {
        let out = run(&["--input-format", format, &xxe, "-e", "string(/)"]);
        assert!(!out.status.success(), "XXE input unexpectedly succeeded: {}", stdout(&out));
        assert!(
            !stdout(&out).contains(secret),
            "file content leaked through XXE: {}",
            stdout(&out)
        );
        let err = stderr(&out);
        assert!(
            err.contains("unsafe XML") && err.contains("external entity"),
            "unexpected XXE error: {}",
            err
        );
    }

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind local DTD listener");
    listener.set_nonblocking(true).expect("nonblocking listener");
    let address = listener.local_addr().expect("listener address");
    let external_dtd = format!(
        r#"<!DOCTYPE root SYSTEM "http://{}/evil.dtd"><root/>"#,
        address
    );
    let out = run(&["--input-format", "xml-strict", &external_dtd, "-e", "name(/*)"]);
    assert!(!out.status.success(), "external DTD unexpectedly accepted");
    assert!(stderr(&out).contains("external DTD"), "stderr: {}", stderr(&out));
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        listener.accept().is_err(),
        "rxidel unexpectedly fetched an external DTD (SSRF)"
    );

    let parameter = r#"<!DOCTYPE root [<!ENTITY % pe SYSTEM "http://127.0.0.1/evil.dtd"> %pe;]><root/>"#;
    let out = run(&["--input-format", "xml-strict", parameter, "-e", "name(/*)"]);
    assert!(!out.status.success(), "parameter entity unexpectedly accepted");
    assert!(stderr(&out).contains("parameter entities"), "stderr: {}", stderr(&out));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn billion_laughs_is_stopped_by_the_entity_budget() {
    let mut dtd = String::from("<!DOCTYPE lolz [<!ENTITY lol \"lol\">");
    let mut previous = "lol".to_string();
    for level in 1..=9 {
        let name = format!("lol{}", level);
        dtd.push_str(&format!(
            "<!ENTITY {} \"{}\">",
            name,
            vec![format!("&{};", previous); 10].join("")
        ));
        previous = name;
    }
    dtd.push_str("]><root>&lol9;</root>");
    let started = Instant::now();
    for format in ["xml-strict", "xml"] {
        let out = run(&["--input-format", format, &dtd, "-e", "string(/)"]);
        assert!(!out.status.success(), "billion laughs unexpectedly succeeded");
        let err = stderr(&out);
        assert!(
            err.contains("resource limit exceeded") && err.contains("entity expansion"),
            "unexpected bomb error: {}",
            err
        );
        assert!(stdout(&out).len() < 10_000, "bomb output was not bounded");
    }
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "entity-bomb rejection was unexpectedly slow: {:?}",
        started.elapsed()
    );
}

#[test]
fn nesting_size_and_node_limits_and_small_internal_dtd_compatibility() {
    let depth = 600;
    let deep = format!("{}x{}", "<a>".repeat(depth), "</a>".repeat(depth));
    let out = run(&["--input-format", "xml-strict", &deep, "-e", "name(/*)"]);
    assert!(!out.status.success(), "deep nesting unexpectedly accepted");
    assert!(stderr(&out).contains("nesting exceeds"), "stderr: {}", stderr(&out));

    let oversized = "x".repeat(MAX_XML_INPUT_BYTES + 1);
    let error = parse_xml_document(&oversized, None, InputFormat::Xml)
        .expect_err("oversized XML unexpectedly accepted");
    assert!(error.0.contains("resource limit exceeded"), "error: {}", error);

    let internal = r#"<?xml version="1.0"?>
<!DOCTYPE note [ <!ENTITY greeting "working well"> ]>
<note>&greeting;</note>"#;
    let out = run(&["--input-format", "xml-strict", internal, "-e", "string(/note)"]);
    assert!(out.status.success(), "small internal DTD failed: {}", stderr(&out));
    assert_eq!(stdout(&out), "working well\n");
}

#[test]
fn constructed_xml_rejects_name_and_comment_pi_injection() {
    let cases = [
        (r#"attribute {"x onload"} {"v"}"#, "XQDY0074"),
        (r#"attribute {"x><injected"} {"v"}"#, "XQDY0074"),
        (r#"comment {"safe--><injected/>"}"#, "XQDY0072"),
        (r#"processing-instruction {"pi"} {"safe?><injected/>"}"#, "XQDY0026"),
    ];
    for (expression, code) in cases {
        let out = run(&["--xquery", expression]);
        assert!(!out.status.success(), "injection expression succeeded: {}", expression);
        let err = stderr(&out);
        assert!(err.contains(code), "expected {} for {}: {}", code, expression, err);
        assert!(!stdout(&out).contains("<injected"), "injected markup was emitted");
    }
    let out = run(&[
        "--xquery",
        r#"serialize((comment {"safe"}, processing-instruction {"pi"} {"data"}))"#,
    ]);
    assert!(out.status.success(), "safe comment/PI failed: {}", stderr(&out));
    assert!(stdout(&out).contains("<!--safe-->"));
    assert!(stdout(&out).contains("<?pi data?>"));
}

#[test]
fn multipage_parser_does_not_hide_dtd_security_errors() {
    let xxe = r#"<!DOCTYPE actions [<!ENTITY e SYSTEM "http://127.0.0.1/evil">]><actions><action><s>ok:=1</s></action></actions>"#;
    let error = match rxidel::multipage::parse_template(xxe, None) {
        Ok(_) => panic!("multipage parser accepted an external entity"),
        Err(error) => error,
    };
    assert!(error.contains("external entity") || error.contains("unsafe XML"), "{}", error);
}

#[test]
fn schema_and_stylesheet_hints_are_not_fetched() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    listener.set_nonblocking(true).expect("nonblocking listener");
    let address = listener.local_addr().expect("listener address");
    let xml = format!(
        r#"<?xml-stylesheet type="text/xsl" href="http://{0}/style.xsl"?><root xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="http://{0}/schema.xsd">ok</root>"#,
        address
    );
    let out = run(&["--input-format", "xml-strict", &xml, "-e", "string(/root)"]);
    assert!(out.status.success(), "ordinary XML hints failed: {}", stderr(&out));
    assert_eq!(stdout(&out), "ok\n");
    std::thread::sleep(Duration::from_millis(30));
    assert!(
        listener.accept().is_err(),
        "XSD or stylesheet hint triggered an unexpected network fetch"
    );
}
