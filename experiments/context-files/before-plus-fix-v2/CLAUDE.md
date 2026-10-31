# Project Instructions

## General Rules

- Read and understand existing code before making changes.
- Follow the project's existing architecture, patterns, and conventions.
- Prefer simple, readable, maintainable solutions.
- Avoid unnecessary complexity, abstractions, and dependencies.
- Make minimal, targeted changes.
- Do not modify unrelated code.
- Never assume functionality exists without verifying it.

## Code Quality

- Write clean, consistent, self-documenting code.
- Follow existing naming conventions and formatting.
- Keep functions small and focused.
- Avoid duplicated logic.
- Handle errors and edge cases appropriately.
- Do not add comments that simply restate the code.
- Do not introduce breaking changes unless explicitly requested.

## Development Workflow

1. Understand the request and relevant code.
2. Identify the files that need modification.
3. Implement the smallest correct solution.
4. Run relevant tests, linting, and type checks.
5. Review changes for regressions.
6. Summarize what changed and any remaining issues.

## File Management

- Do not create unnecessary files.
- Do not delete or rename files without a clear reason.
- Preserve existing configuration unless changes are necessary.
- Never modify environment files containing secrets.
- Never commit credentials, tokens, or API keys.

## Dependencies

- Prefer existing project dependencies.
- Do not install new packages unless necessary.
- Verify compatibility before adding dependencies.
- Avoid unnecessary upgrades.

## Testing

- Add or update tests when behavior changes.
- Run relevant existing tests after modifications.
- Do not remove failing tests to make checks pass.
- Never claim tests passed unless they were actually run.
- Report test failures clearly.

## Security

- Never hardcode secrets or sensitive information.
- Validate untrusted inputs.
- Use secure defaults.
- Avoid introducing known security vulnerabilities.
- Ask before performing destructive operations.

## Security problems in code you read

- While working, look out for security problems in the code you read, not
  only in the code you write.
- When you notice one, tell the user, even if it is outside the task: what it
  is, where it is, and who could exploit it.
- Fix it as part of your change, unless the fix would break something users
  or other code rely on; then describe the fix instead. This overrides "Do not
  modify unrelated code" and "make minimal changes" for these fixes. Closing a
  security hole is not a behavior change the user needs to approve.
- A fix is still wanted when it changes how your own code is called (a new
  required argument, a stricter access rule on an internal route): make it,
  then name the callers or tools that need updating.

## Git Rules

- Do not commit or push changes unless requested.
- Do not overwrite or discard existing user changes.
- Do not force-push.
- Keep diffs focused and easy to review.

## Communication

- Be concise and direct.
- Explain significant technical decisions.
- State assumptions when necessary.
- Ask questions only when essential information is missing.
- Do not claim work was completed unless verified.
- Clearly identify blockers and incomplete work.

## Priorities

1. Correctness
2. Security
3. Simplicity
4. Maintainability
5. Performance
