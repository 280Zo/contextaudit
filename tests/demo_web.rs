use std::sync::OnceLock;

use context_yield::demo::web;
use serde_json::{Value, json};

fn data() -> &'static Value {
    static DATA: OnceLock<Value> = OnceLock::new();
    DATA.get_or_init(|| web::data(42).unwrap())
}

fn case(id: &str) -> &'static Value {
    data()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap()
}

// Catches the page substituting illustrative canned verdicts for computed states.
#[test]
fn web_replay_uses_all_nine_calculated_fixture_cases() {
    assert_eq!(data()["schema"], 1);
    assert_eq!(data()["synthetic"], true);
    assert_eq!(data()["seed"], 42);
    assert_eq!(data()["cases"].as_array().unwrap().len(), 9);
    for (id, verdict, done, phase) in [
        ("improvement", "pass", 36, "final"),
        ("regression", "regression", 36, "final"),
        ("unchanged", "review", 36, "final"),
        ("tradeoff", "review", 36, "final"),
        ("insufficient-evidence", "review", 27, "final"),
        ("checker-error", "review", 36, "final"),
        ("contamination", "review", 36, "final"),
        ("cancellation", "review", 24, "cancelled"),
    ] {
        let case = case(id);
        assert_eq!(case["fixture_sha256"].as_str().unwrap().len(), 64);
        let frame = case["frames"].as_array().unwrap().last().unwrap();
        assert_eq!(frame["verdict"], verdict, "{id}");
        assert_eq!(frame["counts"]["total"], done, "{id}");
        assert_eq!(frame["phase"], phase, "{id}");
        assert_eq!(frame["complete"], phase == "final");
        assert!(
            case["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["path"].as_str().unwrap().contains("baseline/context.txt"))
        );
        assert!(case["files"].as_array().unwrap().iter().any(|f| {
            f["path"]
                .as_str()
                .unwrap()
                .contains("candidate/context.txt")
        }));
    }
    let last = case("improvement")["frames"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    let input = last["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["label"] == "Input tokens")
        .unwrap();
    assert_eq!(input["baseline"], "1,200");
    assert_eq!(input["candidate"], "720");
    assert_eq!(input["assessment"], "better");
    assert_eq!(input["change"], "-40%");
    assert!(
        last["unreported"]
            .as_array()
            .unwrap()
            .contains(&json!("Cost"))
    );
    let provisional = case("improvement")["frames"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["counts"]["total"] == 24)
        .unwrap();
    assert_eq!(provisional["phase"], "provisional");
    assert_eq!(provisional["pairs"], 8);
    assert_eq!(provisional["per_variant"], json!([8, 8, 8]));
}

// Catches unscored/contaminated pairs being displayed as successful measurements.
#[test]
fn web_errors_skips_and_cancellation_stay_distinct_from_verdicts() {
    for (id, outcome) in [
        ("checker-error", "error"),
        ("contamination", "contaminated"),
    ] {
        let frame = case(id)["frames"].as_array().unwrap().last().unwrap();
        assert_eq!(frame["pairs"], 0);
        assert_eq!(frame["counts"][outcome], 12);
        assert_eq!(frame["reasons"], json!(["No usable trials"]));
    }
    let skipped = case("unsupported-coverage")["frames"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(skipped["phase"], "skipped");
    assert!(skipped["verdict"].is_null());
    assert_eq!(skipped["scheduled"], 0);
    assert_eq!(skipped["counts"]["total"], 0);
    assert_eq!(skipped["skipped"].as_array().unwrap().len(), 1);
    let cancelled = case("cancellation")["frames"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(cancelled["scheduled"], 36);
    assert_eq!(cancelled["counts"]["total"], 24);
    assert_eq!(cancelled["preview_visible"], false);
}

// Catches closing-script injection when embedding JSON into a standalone page.
#[test]
fn embedded_json_cannot_break_out_of_its_inert_script_element() {
    let template = "<script type=\"application/json\">__CONTEXT_YIELD_DATA__</script>";
    let payload = json!({ "schema": 1, "synthetic": true, "text": "</script><script>alert('bad')</script>&\u{2028}\u{2029}" });
    let html = web::render(template, &payload).unwrap();
    assert_eq!(html.matches("</script>").count(), 1);
    let body = html
        .split_once('>')
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    assert!(!body.contains('<') && !body.contains('&'));
    assert_eq!(serde_json::from_str::<Value>(body).unwrap(), payload);
    assert!(web::render("missing slot", &payload).is_err());
    assert!(web::render("__CONTEXT_YIELD_DATA____CONTEXT_YIELD_DATA__", &payload).is_err());
    assert!(web::render(template, &json!({"synthetic": false})).is_err());
}
