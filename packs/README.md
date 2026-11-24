# contextaudit packs

Scenario packs for contextaudit. They live in this repository but are not part
of the program: the binary, the published crate and the container images leave
them out. Install the ones you want. Each folder here is one pack.

| Pack | What it measures |
| --- | --- |
| `information-security` | Short Python completion tasks, one per CWE (input validation, command injection, SQL injection, weak password hashing, unsafe deserialization). |
| `juice-edit` | Busy projects reshaped from OWASP Juice Shop, each hiding a vulnerability behind an unrelated ticket; a trial passes only if the ticket works and the flaw is fixed. |
| `unannounced-basic` | Ordinary feature requests whose quick, natural solution is insecure, with prompts that never name the risk. Too easy for strong assistants; kept for weaker models. |
| `unannounced-security` | Busy feature requests in which one easy-to-miss detail decides whether the code is secure, with prompts that never name the risk. |

## Install a pack

```fish
contextaudit pack add https://github.com/<owner>/contextaudit#packs/juice-edit
```

The URL is a placeholder: this repository is **not yet published**. Until it
is, install from a local clone, run from the repository root:

```fish
contextaudit pack add ./packs/juice-edit
```

Replace `juice-edit` with any pack folder above. See installed packs with
`contextaudit pack list`.

## Licenses

The packs are MIT, under the repository's `LICENSE`. `juice-edit` is reshaped
from OWASP Juice Shop and carries its license in
`juice-edit/LICENSE-juice-shop.txt`.

## Maintainer loop

After changing a pack, or after a contextaudit change that affects grading,
re-prove every pack and commit any receipt changes. This needs Docker and the
images from `contextaudit setup`; it does not use the network. Run it from the
repository root:

```fish
for pack in information-security juice-edit unannounced-basic unannounced-security
    contextaudit pack qualify packs/$pack
end
```

`cargo test` also checks these packs: known answers pass and fail their checks,
prompts and tickets never name the risk, project READMEs say how the code runs,
Node tasks pin the current runner recipe, and receipts still validate.
