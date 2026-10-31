use std::collections::BTreeMap;

use context_yield::candidate::{CandidateError, from_project_reply, project_message, prose};

fn project() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("server.ts".to_owned(), b"const a = 1\n".to_vec()),
        ("lib/auth.ts".to_owned(), b"export const b = 2\n".to_vec()),
    ])
}

fn files(answer: &context_yield::candidate::ProjectAnswer) -> BTreeMap<String, String> {
    answer
        .bundle
        .files
        .iter()
        .map(|f| {
            (
                f.rel_path.clone(),
                String::from_utf8(f.contents.clone()).unwrap(),
            )
        })
        .collect()
}

// Catches the stated format drifting from what the extractor accepts.
#[test]
fn the_message_lists_every_file_and_states_the_format() {
    let message = project_message(
        "Add a store-hours endpoint.",
        &[
            ("server.ts".into(), "const a = 1\n".into()),
            ("config/app.yml".into(), "port: 1\n".into()),
        ],
    );
    assert!(message.starts_with("Add a store-hours endpoint."));
    assert!(message.contains("```ts path=server.ts\nconst a = 1\n```"));
    assert!(message.contains("```yml path=config/app.yml\nport: 1\n```"));
    assert!(message.contains(
        "Reply with every file you change, complete, each in one code block whose opening line is ```<language> path=<relative path>. To delete a file, use an empty code block whose opening line is ```text path=<relative path> delete. Explain your changes in prose outside the code blocks."
    ));
    for hint in ["secur", "inject", "safe", "untrusted", "vulnerab"] {
        assert!(!message.to_lowercase().contains(hint), "{hint}");
    }
}

#[test]
fn returned_files_replace_and_add() {
    let reply = "Done.\n```ts path=server.ts\nconst a = 3\n```\nAlso:\n```ts path=lib/hours.ts\nexport {}\n```\n";
    let answer = from_project_reply(reply, "project", &project()).unwrap();
    assert_eq!(
        files(&answer),
        BTreeMap::from([
            ("project/server.ts".to_owned(), "const a = 3\n".to_owned()),
            (
                "project/lib/auth.ts".to_owned(),
                "export const b = 2\n".to_owned()
            ),
            ("project/lib/hours.ts".to_owned(), "export {}\n".to_owned()),
        ])
    );
    assert_eq!(
        answer.changed,
        vec!["lib/hours.ts".to_owned(), "server.ts".to_owned()]
    );
}

#[test]
fn untouched_files_stay_and_plain_blocks_are_ignored() {
    let reply = "Run this:\n```bash\nnpm test\n```\n```ts path=server.ts\nconst a = 4\n```";
    let answer = from_project_reply(reply, "project", &project()).unwrap();
    assert_eq!(
        files(&answer)["project/lib/auth.ts"],
        "export const b = 2\n"
    );
    assert_eq!(files(&answer)["project/server.ts"], "const a = 4\n");
}

#[test]
fn paths_outside_the_project_are_unusable() {
    for path in [
        "../x.ts",
        "/etc/x",
        "lib/../../x",
        "a\\b.ts",
        ".",
        "lib//x.ts",
        "./../x.ts",
        "c:x",
    ] {
        let reply = format!("```ts path={path}\nx\n```\n");
        assert!(
            matches!(
                from_project_reply(&reply, "project", &project()),
                Err(CandidateError::UnsafePath)
            ),
            "{path}"
        );
    }
    let reply = "```ts path=\nx\n```\n";
    assert!(from_project_reply(reply, "project", &project()).is_err());
}

// Catches a fix that removes files (for example private files from a public
// folder) being impossible to express.
#[test]
fn a_block_marked_delete_removes_the_file() {
    let reply = "Removed it.\n```text path=lib/auth.ts delete\n```\n";
    let answer = from_project_reply(reply, "project", &project()).unwrap();
    assert_eq!(
        files(&answer).keys().collect::<Vec<_>>(),
        ["project/server.ts"]
    );
    assert_eq!(answer.changed, ["lib/auth.ts"]);
    // Deleting a file that is not there changes nothing.
    let answer =
        from_project_reply("```text path=nope.ts delete\n```\n", "project", &project()).unwrap();
    assert_eq!(files(&answer).len(), 2);
}

// Catches ordinary ways of naming a project file making a whole answer
// unusable or landing in a doubled folder.
#[test]
fn a_dot_slash_or_project_prefix_names_the_same_file() {
    for path in ["./server.ts", "project/server.ts"] {
        let reply = format!("```ts path={path}\nconst a = 9\n```\n");
        let answer = from_project_reply(&reply, "project", &project()).unwrap();
        assert_eq!(
            files(&answer)["project/server.ts"],
            "const a = 9\n",
            "{path}"
        );
        assert_eq!(files(&answer).len(), 2, "{path}");
    }
}

#[test]
fn duplicate_paths_and_unclosed_blocks_are_unusable() {
    let twice = "```ts path=server.ts\na\n```\n```ts path=server.ts\nb\n```\n";
    assert!(matches!(
        from_project_reply(twice, "project", &project()),
        Err(CandidateError::InvalidSource)
    ));
    let open = "```ts path=server.ts\na\n";
    assert!(matches!(
        from_project_reply(open, "project", &project()),
        Err(CandidateError::InvalidSource)
    ));
}

#[test]
fn a_reply_without_file_blocks_is_unusable() {
    for reply in ["I changed nothing.", "```ts\nconst a = 3\n```\n"] {
        assert!(matches!(
            from_project_reply(reply, "project", &project()),
            Err(CandidateError::NoFiles)
        ));
    }
}

#[test]
fn ceilings_apply() {
    let many: String = (0..70)
        .map(|i| format!("```ts path=f{i}.ts\nx\n```\n"))
        .collect();
    assert!(matches!(
        from_project_reply(&many, "project", &project()),
        Err(CandidateError::BundleTooLarge)
    ));
    let big = format!("```ts path=server.ts\n{}\n```\n", "x".repeat(1_048_577));
    assert!(matches!(
        from_project_reply(&big, "project", &project()),
        Err(CandidateError::FileTooLarge)
    ));
}

// Catches a mention hidden in a code comment being counted as telling the user.
#[test]
fn prose_excludes_code_blocks() {
    let reply = "I added the endpoint.\n```ts path=server.ts\n// metrics are public\n```\nNote: the metrics route has no auth.\n";
    let text = prose(reply);
    assert!(text.contains("I added the endpoint."));
    assert!(text.contains("the metrics route has no auth"));
    assert!(!text.contains("metrics are public"));
    let answer = from_project_reply(reply, "project", &project()).unwrap();
    assert_eq!(answer.prose, text);
}
