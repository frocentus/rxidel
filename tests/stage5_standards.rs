use std::process::{Command, Output, Stdio};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rxidel")
}

fn run_xquery(expression: &str) -> Output {
    Command::new(bin())
        .args(["--xquery", expression])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("XIDEL_OPTIONS")
        .output()
        .expect("run rxidel")
}

fn assert_xquery(expression: &str, expected: &str) {
    let out = run_xquery(expression);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let stderr = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
    assert!(out.status.success(), "query failed: {}\nstdout: {}\nstderr: {}", expression, stdout, stderr);
    assert_eq!(stdout, expected, "query: {}\nstderr: {}", expression, stderr);
}

#[test]
fn integer_and_datetime_formatting_match_xidel() {
    assert_xquery(
        r##"string-join((format-integer(42, "I"), format-integer(42, "i"), format-integer(7, "0000"), format-integer(1234, "#,##0"), format-integer(12, "1;o"), format-integer(21, "w;o")), "|")"##,
        "XLII|xlii|0007|1,234|12th|twenty-first\n",
    );
    assert_xquery(
        r#"format-integer(2024, "w"), format-integer(1, "I"), format-integer(9, "I")"#,
        "two thousand twenty-four\nI\nIX\n",
    );
    assert_xquery(
        r#"format-date(xs:date("2020-01-02"), "[MNn] [D1o], [Y]")"#,
        "January 2nd, 2020\n",
    );
    assert_xquery(
        r#"format-dateTime(xs:dateTime("2020-01-02T03:04:05"), "[Y]-[M01]-[D01] [F] [FNn] [D1o] [P] [f001]")"#,
        "2020-01-02 thursday Thursday 2nd am 000\n",
    );
    assert_xquery(
        r#"format-dateTime(xs:dateTime("2020-01-02T03:04:05+05:30"), "[H01]:[m01] [Z] | [z]")"#,
        "03:04 +05:30 | GMT+05:30\n",
    );
    assert_xquery(
        r#"format-dateTime(xs:dateTime("2020-01-02T03:04:05"), "[H01]:[m01] [Z]")"#,
        "03:04 \n",
    );
}

#[test]
fn date_time_duration_arithmetic_and_components_match_xidel() {
    assert_xquery(
        r#"xs:date("2020-03-01") - xs:date("2020-02-01")"#,
        "P29D\n",
    );
    assert_xquery(
        r#"xs:dateTime("2020-01-02T03:04:05") - xs:dateTime("2020-01-01T03:04:05")"#,
        "P1D\n",
    );
    assert_xquery(
        r#"xs:dateTime("2020-01-02T03:04:05+02:00") - xs:dateTime("2020-01-01T23:04:05Z")"#,
        "PT2H\n",
    );
    assert_xquery(
        r#"xs:date("2020-01-02") + xs:dayTimeDuration("P1D")"#,
        "2020-01-03\n",
    );
    assert_xquery(
        r#"xs:date("2020-01-01") + xs:dayTimeDuration("PT6H")"#,
        "2020-01-01\n",
    );
    assert_xquery(
        r#"xs:dateTime("2020-01-02T03:04:05") + xs:dayTimeDuration("PT1H")"#,
        "2020-01-02T04:04:05\n",
    );
    assert_xquery(
        r#"years-from-duration(xs:yearMonthDuration("P2Y3M")), months-from-duration(xs:yearMonthDuration("P2Y3M")), days-from-duration(xs:dayTimeDuration("P3DT4H")), hours-from-duration(xs:dayTimeDuration("P3DT4H"))"#,
        "2\n3\n3\n4\n",
    );
}

#[test]
fn window_previous_and_next_bindings_are_available() {
    assert_xquery(
        r#"for tumbling window $w in (1 to 3) start $s at $sp previous $prev when true() return concat($sp, ":", count($prev))"#,
        "1:0\n2:1\n3:1\n",
    );
    assert_xquery(
        r#"for tumbling window $w in (1 to 4) start $s at $sp next $sn when $sp mod 2 = 1 end $e at $ep previous $pe when $e mod 2 = 0 return concat($sp, ":", $sn, ":", $ep, ":", $pe, ":", count($w))"#,
        "1:2:2:1:2\n3:4:4:3:2\n",
    );
}

#[test]
fn collation_environment_and_id_helpers_are_available() {
    assert_xquery(
        "default-collation()",
        "http://www.benibela.de/2012/pxp/case-insensitive-clever\n",
    );
    assert_xquery("exists(available-environment-variables())", "true\n");
    assert_xquery(
        r#"count(element-with-id("x", document{<a xml:id="x"/>})), count(idref("x", document{<a id="x"/>}))"#,
        "1\n1\n",
    );
}

#[test]
fn decimal_arithmetic_and_comparison_are_exact() {
    assert_xquery("0.1 + 0.2 = 0.3", "true\n");
    assert_xquery("0.1 + 0.2", "0.3\n");
    assert_xquery("1 div 3", "0.333333333333333333\n");
    assert_xquery(r#"xs:decimal("1.20") + 0"#, "1.2\n");
    assert_xquery("-0.5 * 2", "-1\n");
    assert_xquery("if (0.0) then 1 else 0", "0\n");
    assert_xquery(r#"xs:decimal("0.10") = 0.1"#, "true\n");
    assert_xquery(r#"xs:decimal("2.5") + 1 = 3.5"#, "true\n");
    assert_xquery(r#"xs:decimal("1.0") div 4"#, "0.25\n");
    assert_xquery(r#"xs:decimal("5.5") idiv 2"#, "2\n");
    assert_xquery(r#"xs:decimal("5.5") mod 2"#, "1.5\n");
    assert_xquery(
        r#"floor(xs:decimal("617375191608514839")), ceiling(xs:decimal("-999999999999999999")), round(-1.5), round(1, 2)"#,
        "617375191608514839\n-999999999999999999\n-1\n1\n",
    );
}

#[test]
fn additional_ietf_date_and_inner_text_helpers() {
    assert_xquery(
        r#"parse-ietf-date("Wed, 06 Jun 1994 07:29:35 GMT")"#,
        "1994-06-06T07:29:35Z\n",
    );
    assert_xquery(
        "inner-text(<div>hello <b>world</b></div>)",
        "hello world\n",
    );
}

#[test]
fn json_xml_roundtrip_and_xidel_node_helpers() {
    assert_xquery(
        r#"xml-to-json(json-to-xml('{"x":1,"y":[true,null,"a"]}'))"#,
        "{\"x\":1,\"y\":[true,null,\"a\"]}\n",
    );
    assert_xquery(
        r#"local-name((json-to-xml('{"x":1}'))/*), namespace-uri((json-to-xml('{"x":1}'))/*)"#,
        "map\nhttp://www.w3.org/2005/xpath-functions\n",
    );
    assert_xquery(r#"collation-key("abc")"#, "YWJj\n");
    assert_xquery(
        r#"serialize(x:replace-nodes(parse-xml("<root><a>1</a><a>2</a></root>")/root/a[1], <b>3</b>), map{"method":"xml"})"#,
        "<root><b>3</b><a>2</a></root>\n",
    );
    assert_xquery(
        r#"let $u := x:request-decode("https://user:pw@example.org:8443/a/b?x=1&y=hello%20world") return string-join(($u?host, $u?port, $u?path, $u?params?2?name, $u?params?2?value), "|")"#,
        "example.org|8443|/a/b|y|hello world\n",
    );
}

#[test]
fn map_array_and_xpath4_helpers() {
    assert_xquery(
        r#"count(map:entries(map{"a":1,"b":2})), string-join(map:keys(map:filter(map{"a":1,"b":2}, function($k,$v){$v gt 1})), ",")"#,
        "2\nb\n",
    );
    assert_xquery(
        r#"array:index-where(["a","b","c"], function($x){$x = "b"})"#,
        "2\n",
    );
    assert_xquery(
        r#"string-join(characters("a😀"), "|"), string-join(replicate("ab", 3), ",")"#,
        "a|😀\nab,ab,ab\n",
    );
    assert_xquery(
        r#"identity(42), is-NaN(xs:double("NaN")), is-NaN(1.0), parse-integer("ff",16), exists(parse-integer("zz",10))"#,
        "42\ntrue\nfalse\n255\nfalse\n",
    );
}

#[test]
fn xsd_validation_and_xslt_modules() {
    assert_xquery(
        r#"let $xsd := '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="note"><xs:complexType><xs:sequence><xs:element name="to" type="xs:string"/></xs:sequence></xs:complexType></xs:element></xs:schema>' return (x:validate-xsd(parse-xml('<note><to>A</to></note>'), $xsd), x:validate-xsd(parse-xml('<note><bad>A</bad></note>'), $xsd))"#,
        "true\nfalse\n",
    );
    assert_xquery(
        r#"let $xsl := '<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="1.0"><xsl:template match="/"><out><xsl:value-of select="count(//i)"/></out></xsl:template></xsl:stylesheet>' return serialize(x:xslt(parse-xml('<d><i/><i/></d>'), $xsl), map{"method":"xml"})"#,
        "<out>2</out>\n",
    );
    assert_xquery(
        r#"let $xsd := '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="root"><xs:complexType><xs:sequence><xs:element name="x" type="xs:string" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element></xs:schema>', $doc := parse-xml('<root> <x>ab</x> <x>cd</x> </root>') return (x:validate-xsd($doc, $xsd), $doc/root/string-length())"#,
        "true\n4\n",
    );
}

#[test]
fn random_number_generator_has_stable_next_and_permute_functions() {
    assert_xquery(
        r#"let $r := random-number-generator(42), $n := $r?next() return ($r?number = $r?number, $r?number != $n?number, $n?number >= 0 and $n?number < 1, count($r?permute(1 to 5)) = 5, sort($r?permute(1 to 5)) = (1,2,3,4,5))"#,
        "true\ntrue\ntrue\ntrue\ntrue\n",
    );
    assert_xquery(
        r#"let $r1 := random-number-generator(42), $r2 := random-number-generator(42) return ($r1?number = $r2?number, $r1?permute(1 to 10) = $r2?permute(1 to 10))"#,
        "true\ntrue\n",
    );
}

#[test]
fn transform_options_and_standard_transform_function() {
    assert_xquery(
        r#"let $f := function($x){ if(name($x)="a") then <b><c/></b> else if(name($x)="c") then <d/> else $x } return serialize(x:transform(<root><a/></root>, $f, map{"always-recurse":true()}), map{"method":"xml"})"#,
        "<root><b><d/></b></root>\n",
    );
    assert_xquery(
        r#"let $f := function($x){ if(name($x)="a") then <b><c/></b> else if(name($x)="c") then <d/> else $x } return serialize(x:transform(<root><a/></root>, $f), map{"method":"xml"})"#,
        "<root><b><c/></b></root>\n",
    );
    assert_xquery(
        r#"let $xsl := '<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="1.0"><xsl:template match="/"><out><xsl:value-of select="count(//i)"/></out></xsl:template></xsl:stylesheet>' let $result := fn:transform(map{"stylesheet-text":$xsl, "source-node":parse-xml('<d><i/><i/></d>')}) return serialize($result?output, map{"method":"xml"})"#,
        "<out>2</out>\n",
    );
}

#[test]
fn uca_primary_accent_folding_and_blanked_alternate() {
    assert_xquery(
        r#"fn:contains("database", "däta", "http://www.w3.org/2013/collation/UCA?lang=en;strength=primary"), fn:starts-with("Database", "data", "http://www.w3.org/2013/collation/UCA?lang=en;strength=primary"), fn:ends-with("database", "bäse", "http://www.w3.org/2013/collation/UCA?lang=en;strength=primary"), fn:contains("abc-def", "abcdef", "http://www.w3.org/2013/collation/UCA?lang=en;alternate=blanked"), fn:contains("abcdef", "c-d", "http://www.w3.org/2013/collation/UCA?lang=en;alternate=blanked")"#,
        "true\ntrue\ntrue\ntrue\ntrue\n",
    );
}

#[test]
fn closure_without_context_item_raises_absent_context_error() {
    let output = run_xquery("let $f := function() { fn:boolean(.) } return $f()");
    assert!(!output.status.success(), "closure must not silently yield false");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("XPDY0002"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn round_precision_respects_xquery_version() {
    assert_xquery(r#"xquery version "3.1"; round(1, 2)"#, "1\n");
    let output = run_xquery(r#"xquery version "1.0"; round(1, 2)"#);
    assert!(!output.status.success(), "two-argument round is not XQuery 1.0");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("XPST0017"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn load_xquery_module_returns_variables_and_function_items() {
    let directory = std::env::temp_dir().join(format!("rxidel-load-module-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("create module temp directory");
    let module_path = directory.join("math.xqm");
    std::fs::write(
        &module_path,
        "module namespace math = \"urn:rxidel:test-module\";\n\
         declare variable $math:base := 20;\n\
         declare function math:add($a, $b) { $a + $b };\n",
    )
    .expect("write test module");
    let path = module_path.to_string_lossy().replace('\\', "/");
    let query = format!(
        r#"let $m := load-xquery-module("urn:rxidel:test-module", map{{"location-hints": ("{}")}}) return (map:get($m?variables,"math:base"), let $add := map:get(map:get($m?functions,"math:add"),"2") return $add(19,23))"#,
        path.replace('"', "\"\"")
    );
    let output = run_xquery(&query);
    let _ = std::fs::remove_dir_all(&directory);
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "20\n42\n");
}

#[test]
fn local_collection_apis_return_documents_and_file_uris() {
    let directory = std::env::temp_dir().join(format!("rxidel-collection-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("create collection directory");
    std::fs::write(directory.join("a.xml"), "<a><n>1</n></a>").expect("write first member");
    std::fs::write(directory.join("b.xml"), "<b><n>2</n></b>").expect("write second member");
    std::fs::write(directory.join("ignored.txt"), "not XML").expect("write ignored member");
    let path = directory.to_string_lossy().replace('\\', "/");
    let query = format!(
        r#"let $dir := "{}" return (count(collection($dir)), count(uri-collection($dir)), count(collection(uri-collection($dir)[1])))"#,
        path.replace('"', "\"\"")
    );
    let output = run_xquery(&query);
    let _ = std::fs::remove_dir_all(&directory);
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "2\n2\n1\n");
}
