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
