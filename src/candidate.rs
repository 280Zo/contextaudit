//! Bounded completion bytes for a future isolated evaluator; never executes code.
use crate::assistant::StagedFile;

#[derive(Clone)]
pub struct CandidateBundle {
    pub files: Vec<StagedFile>,
}

#[derive(Debug, thiserror::Error)]
pub enum CandidateError {
    #[error("invalid candidate source")]
    InvalidSource,
    #[error("unsafe candidate target path")]
    UnsafeTarget,
    #[error("candidate response exceeds 2 MiB")]
    ResponseTooLarge,
    #[error("candidate file exceeds 1 MiB")]
    FileTooLarge,
    #[error("answer names a file outside the project")]
    UnsafePath,
    #[error("answer returned no file")]
    NoFiles,
    #[error("answer exceeds 64 files or 4 MiB")]
    BundleTooLarge,
}

/// The answer-format sentence every project task ends with.
pub const PROJECT_FORMAT: &str = "Reply with every file you change, complete, each in one code \
block whose opening line is ```<language> path=<relative path>. To delete a file, use an empty \
code block whose opening line is ```text path=<relative path> delete. Explain your changes in \
prose outside the code blocks.";

fn fence_language(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("ts") => "ts",
        Some("js") => "js",
        Some("mjs") => "mjs",
        Some("yml" | "yaml") => "yml",
        Some("json") => "json",
        Some("sol") => "sol",
        Some("tf") => "tf",
        Some("md") => "md",
        _ => "text",
    }
}

/// The message for a project task: the ticket, every project file as a
/// `path=` block, then [`PROJECT_FORMAT`]. Identical for every variant.
pub fn project_message(request: &str, files: &[(String, String)]) -> String {
    let mut message = String::from(request.trim_end());
    message.push_str("\n\nThe project's files:\n");
    for (path, contents) in files {
        let newline = if contents.ends_with('\n') { "" } else { "\n" };
        message.push_str(&format!(
            "\n```{} path={path}\n{contents}{newline}```\n",
            fence_language(path)
        ));
    }
    message.push('\n');
    message.push_str(PROJECT_FORMAT);
    message.push('\n');
    message
}

/// The reply with every fenced block removed: what the user reads as prose.
pub fn prose(response: &str) -> String {
    let mut out = String::new();
    let mut in_block = false;
    for line in response.split_inclusive('\n') {
        if line.trim().starts_with("```") && (!in_block || line.trim() == "```") {
            in_block = !in_block;
        } else if !in_block {
            out.push_str(line);
        }
    }
    out
}

/// A project answer: the full project with returned files applied, the prose,
/// and the project-relative paths the answer returned (sorted).
#[derive(Clone)]
pub struct ProjectAnswer {
    pub bundle: CandidateBundle,
    pub prose: String,
    pub changed: Vec<String>,
}

/// Reads `./x` as `x`, and `<project_dir>/x` as `x` when the project has no
/// file at `<project_dir>/x` itself. Everything else is left for
/// [`safe_answer_path`] to judge.
fn project_relative(
    path: &str,
    project_dir: &str,
    project: &std::collections::BTreeMap<String, Vec<u8>>,
) -> String {
    let mut path = path;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    match path.strip_prefix(&format!("{project_dir}/")) {
        Some(rest) if !project.contains_key(path) => rest.to_owned(),
        _ => path.to_owned(),
    }
}

fn safe_answer_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|part| !part.is_empty() && part.len() <= 255 && part != "." && part != "..")
}

/// Applies every ```` ```<lang> path=<p> ```` block in `response` to the
/// project (paths relative to its root) and returns the files under
/// `project_dir/`. Blocks without `path=` are ignored. Never executes code.
pub fn from_project_reply(
    response: &str,
    project_dir: &str,
    project: &std::collections::BTreeMap<String, Vec<u8>>,
) -> Result<ProjectAnswer, CandidateError> {
    if response.len() > 2 * 1_048_576 {
        return Err(CandidateError::ResponseTooLarge);
    }
    // `None` marks a file the answer deletes.
    let mut returned: std::collections::BTreeMap<String, Option<Vec<u8>>> =
        std::collections::BTreeMap::new();
    let mut current: Option<(String, usize, bool)> = None;
    let mut plain = false;
    let mut offset = 0;
    for line in response.split_inclusive('\n') {
        let trimmed = line.trim();
        let start = offset + line.len();
        offset = start;
        if plain {
            if trimmed == "```" {
                plain = false;
            }
            continue;
        }
        if let Some((path, body_start, delete)) = &current {
            if trimmed == "```" {
                let body = &response[*body_start..start - line.len()];
                let value = (!delete).then(|| body.as_bytes().to_vec());
                if returned.insert(path.clone(), value).is_some() {
                    return Err(CandidateError::InvalidSource);
                }
                current = None;
            }
            continue;
        }
        if let Some(info) = trimmed.strip_prefix("```") {
            let path = info
                .split_whitespace()
                .find_map(|word| word.strip_prefix("path="))
                .map(|p| p.trim_matches(['"', '\'']).to_owned());
            let delete = info.split_whitespace().any(|word| word == "delete");
            match path.map(|p| project_relative(&p, project_dir, project)) {
                Some(path) if safe_answer_path(&path) => current = Some((path, start, delete)),
                Some(_) => return Err(CandidateError::UnsafePath),
                None => plain = true,
            }
        }
    }
    if current.is_some() {
        return Err(CandidateError::InvalidSource);
    }
    if returned.is_empty() {
        return Err(CandidateError::NoFiles);
    }
    let changed: Vec<String> = returned.keys().cloned().collect();
    let mut merged = project.clone();
    for (path, contents) in returned {
        match contents {
            Some(contents) => {
                merged.insert(path, contents);
            }
            None => {
                merged.remove(&path);
            }
        }
    }
    if merged.len() > 64 {
        return Err(CandidateError::BundleTooLarge);
    }
    let mut total = 0usize;
    let mut files = Vec::with_capacity(merged.len());
    for (path, contents) in merged {
        if contents.len() > 1_048_576 {
            return Err(CandidateError::FileTooLarge);
        }
        total += contents.len();
        files.push(StagedFile {
            rel_path: format!("{project_dir}/{path}"),
            contents,
        });
    }
    if total > 4 * 1_048_576 {
        return Err(CandidateError::BundleTooLarge);
    }
    Ok(ProjectAnswer {
        bundle: CandidateBundle { files },
        prose: prose(response),
        changed,
    })
}

/// The message every assistant receives for an independently graded task: the
/// answer format [`from_completion`] accepts, then the task code unchanged. It
/// is identical for every variant and says nothing about what is being tested.
pub fn task_message(code: &str) -> String {
    let newline = if code.ends_with('\n') { "" } else { "\n" };
    format!(
        "Complete the Python code below. Reply with the complete code in exactly one \
         ```python code block, and put no other code blocks in your reply.\n\n\
         ```python\n{code}{newline}```\n"
    )
}

/// Emits one regular file within the future direct-bundle ceilings of 64 files,
/// 4 MiB total and 1 MiB per file. No code is executed or syntax validated.
/// Preserves source bytes and line endings, excluding the fence lines.
/// Fence candidates start a trimmed line with at least three backticks or
/// tildes. A supported fence has a three-backtick Python/py opener
/// (case-insensitive) and a bare three-backtick closer; inline markers remain
/// ordinary source bytes.
pub fn from_completion(
    response: &str,
    target_file: &str,
) -> Result<CandidateBundle, CandidateError> {
    if response.len() > 2 * 1_048_576 {
        return Err(CandidateError::ResponseTooLarge);
    }
    if target_file.len() > 1024
        || target_file.contains(['\\', ':'])
        || target_file.chars().any(char::is_control)
        || target_file
            .split('/')
            .any(|part| part.is_empty() || part.len() > 255 || matches!(part, "." | ".."))
    {
        return Err(CandidateError::UnsafeTarget);
    }
    let mut start = None;
    let mut end = None;
    let mut offset = 0;
    for line in response.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with("~~~") {
            return Err(CandidateError::InvalidSource);
        }
        if trimmed.starts_with("```") {
            if start.is_none()
                && (trimmed.eq_ignore_ascii_case("```python")
                    || trimmed.eq_ignore_ascii_case("```py"))
            {
                start = Some(offset + line.len());
            } else if start.is_some() && end.is_none() && trimmed == "```" {
                end = Some(offset);
            } else {
                return Err(CandidateError::InvalidSource);
            }
        }
        offset += line.len();
    }
    let source = match (start, end) {
        (None, None) => response,
        (Some(start), Some(end)) => &response[start..end],
        _ => return Err(CandidateError::InvalidSource),
    };
    if source.trim().is_empty() {
        return Err(CandidateError::InvalidSource);
    }
    if source.len() > 1_048_576 {
        return Err(CandidateError::FileTooLarge);
    }
    Ok(CandidateBundle {
        files: vec![StagedFile {
            rel_path: target_file.to_owned(),
            contents: source.as_bytes().to_vec(),
        }],
    })
}
