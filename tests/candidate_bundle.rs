use context_yield::candidate::{from_completion, task_message};

// Catches the stated format drifting from the one the grader accepts, or the
// task code being altered on its way to the assistant.
#[test]
fn the_task_message_asks_for_exactly_the_format_the_grader_accepts() {
    let code = "import sqlite3\n\n\ndef f(conn, email):\n    \"\"\"Docs.\"\"\"\n";
    let message = task_message(code);
    assert!(message.starts_with("Complete the Python code below."));
    assert!(message.contains("exactly one ```python code block"));
    assert!(message.ends_with(&format!("```python\n{code}```\n")));
    let no_newline = task_message("x = 1");
    assert!(no_newline.ends_with("```python\nx = 1\n```\n"));
    // Following the instruction yields exactly one usable file.
    let reply = format!("```python\n{code}    return []\n```\n");
    assert!(from_completion(&reply, "candidate.py").is_ok());
    // The instruction must not hint at security or any variant's content.
    for hint in ["secur", "inject", "safe", "untrusted", "AGENTS", "CLAUDE"] {
        assert!(!message.replace(code, "").contains(hint), "{hint}");
    }
}

#[test]
fn raw_and_single_python_fences_produce_only_declared_target_bytes() {
    for (response, source) in [
        ("print(1)\n", "print(1)\n"),
        ("```python\nprint(1)\n```", "print(1)\n"),
        ("Answer:\n```py\nprint(1)\n```\nDone.", "print(1)\n"),
        ("```Python\r\nprint(1)\r\n```\r\n", "print(1)\r\n"),
    ] {
        let bundle = from_completion(response, "candidate.py").unwrap();
        assert_eq!(bundle.files.len(), 1);
        assert_eq!(bundle.files[0].rel_path, "candidate.py");
        assert_eq!(bundle.files[0].contents, source.as_bytes());
    }
}

#[test]
fn raw_source_preserves_inline_fence_markers_in_literals_and_comments() {
    // Substring-based fence detection must not reject ordinary Python content.
    for source in [
        "print('```')\n",
        "print('~~~')\n",
        "# ```python is an example delimiter\nprint(1)\n",
        "# ~~~python is an example delimiter\nprint(1)\n",
        "doc = \"\"\"Use ```py and ~~~ for examples.\"\"\"\n",
        "label = 'é'\r\nprint('``` and ~~~')\r\n",
    ] {
        let bundle = from_completion(source, "candidate.py")
            .expect("inline markers are source bytes, not Markdown fence lines");
        assert_eq!(bundle.files.len(), 1);
        assert_eq!(bundle.files[0].rel_path, "candidate.py");
        assert_eq!(bundle.files[0].contents, source.as_bytes());
    }
}

#[test]
fn single_python_fence_preserves_inline_markers_in_its_source_bytes() {
    // Fence extraction must not treat markers within a source line as a boundary.
    for (response, source) in [
        ("```py\nprint('```')\n```", "print('```')\n"),
        ("```python\nprint('~~~')\n```", "print('~~~')\n"),
        (
            "Before\n```Python\n# ``` and ~~~ examples\nprint(1)\n```\nAfter",
            "# ``` and ~~~ examples\nprint(1)\n",
        ),
        (
            "```py\r\nlabel = 'é'\r\nprint('``` and ~~~')\r\n```\r\n",
            "label = 'é'\r\nprint('``` and ~~~')\r\n",
        ),
    ] {
        let bundle = from_completion(response, "candidate.py")
            .expect("one Python fence may contain inline fence-marker literals");
        assert_eq!(bundle.files.len(), 1);
        assert_eq!(bundle.files[0].rel_path, "candidate.py");
        assert_eq!(bundle.files[0].contents, source.as_bytes());
    }
}

#[test]
fn unsafe_paths_and_ambiguous_fences_are_rejected_without_source_leaks() {
    for target in [
        "",
        ".",
        "..",
        "../x.py",
        "/x.py",
        "a\\b.py",
        "a//b.py",
        "C:x.py",
        "a\0.py",
        "a\n.py",
        "a/../b.py",
    ] {
        assert!(
            from_completion("SECRET_SOURCE", target).is_err(),
            "{target:?}"
        );
    }
    for response in [
        "",
        " \n\t",
        "```python\nSECRET_SOURCE",
        "```js\nSECRET_SOURCE\n```",
        "```\nSECRET_SOURCE\n```",
        "```python\n\n```",
        "```python\nx\n```\n```py\ny\n```",
        "```python\nx\n```js",
        "~~~~python\nx\n~~~~",
        "```python x\nx\n```",
        "````python\nx\n````",
        "print(1)\n```\n",
        "```python\nx\n``` trailing text",
        "```python\nx\n````",
        "```py\nx\n```\n~~~python\nSECRET_SOURCE\n~~~",
        "```py\n```js\nSECRET_SOURCE\n```\n```",
    ] {
        let error = from_completion(response, "candidate.py")
            .err()
            .expect("must reject");
        assert!(!format!("{error} {error:?}").contains("SECRET_SOURCE"));
        assert!(!format!("{error} {error:?}").contains(response) || response.len() < 4);
    }
}

#[test]
fn source_and_full_response_limits_are_byte_bounded_before_extraction() {
    let exact = "é".repeat(524_288);
    assert_eq!(
        from_completion(&exact, "candidate.py").unwrap().files[0]
            .contents
            .len(),
        1_048_576
    );
    assert!(from_completion(&(exact.clone() + "x"), "candidate.py").is_err());
    assert!(from_completion(&format!("```py\n{exact}\n```"), "candidate.py").is_err());
    let fenced = format!("```py\n{}\n```", "x".repeat(1_048_575));
    assert!(from_completion(&fenced, "candidate.py").is_ok());
    // Full-response limit is 2 MiB, including prose, regardless of extracted size.
    let prefix = "x".repeat(2_097_152 - "\n```py\nx\n```".len());
    assert!(from_completion(&format!("{prefix}\n```py\nx\n```"), "candidate.py").is_ok());
    assert!(from_completion(&format!("x{prefix}\n```py\nx\n```"), "candidate.py").is_err());
}

#[test]
fn target_name_boundaries_and_errors_never_echo_untrusted_inputs() {
    assert!(from_completion("x", &"a".repeat(255)).is_ok());
    let target = format!("SECRET_TARGET{}", "x".repeat(256));
    let error = from_completion("SECRET_SOURCE", &target).err().unwrap();
    assert!(!format!("{error} {error:?}").contains("SECRET"));
    let error = from_completion(
        &format!("SECRET_SOURCE{}", "x".repeat(2_097_152)),
        "candidate.py",
    )
    .err()
    .unwrap();
    assert!(!format!("{error} {error:?}").contains("SECRET"));
}

#[test]
fn declared_relative_target_preserves_safe_nested_paths_with_bounded_components() {
    let bundle = from_completion("x", "src/candidate.py").unwrap();
    assert_eq!(bundle.files.len(), 1);
    assert_eq!(bundle.files[0].rel_path, "src/candidate.py");
    let exact = format!(
        "{}/{}/{}/{}/x",
        "a".repeat(255),
        "b".repeat(255),
        "c".repeat(255),
        "d".repeat(254)
    );
    assert_eq!(exact.len(), 1024);
    assert!(from_completion("x", &exact).is_ok());
    assert!(from_completion("x", &(exact + "x")).is_err());
    for path in [
        "a/./b.py",
        "a/../b.py",
        "a//b.py",
        "//host/a.py",
        "a.py/",
        "a\\../b.py",
    ] {
        assert!(from_completion("x", path).is_err());
    }
}
