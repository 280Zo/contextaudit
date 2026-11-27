//! Image recipes (Dockerfile plus lockfiles) compiled into the binary, so an
//! installed `contextaudit` can build its own images without a source checkout.

use sha2::{Digest, Sha256};

/// Image label that records which recipe hash an image was built from.
pub const RECIPE_LABEL: &str = "contextaudit.recipe";

#[derive(Debug)]
pub struct Recipe {
    pub image: &'static str,
    pub files: &'static [(&'static str, &'static [u8])],
}

macro_rules! recipe {
    ($image:literal, $dir:literal) => {
        Recipe {
            image: $image,
            files: &[
                (
                    "Dockerfile",
                    include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/",
                        $dir,
                        "/Dockerfile"
                    )),
                ),
                (
                    "package.json",
                    include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/",
                        $dir,
                        "/package.json"
                    )),
                ),
                (
                    "package-lock.json",
                    include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"),
                        "/",
                        $dir,
                        "/package-lock.json"
                    )),
                ),
            ],
        }
    };
}

pub const RECIPES: [Recipe; 3] = [
    recipe!("contextaudit/claude-code:2.1.308", "assistants/claude-code"),
    recipe!("contextaudit/opencode:2.1.3", "assistants/opencode"),
    recipe!("contextaudit/node-candidate:1", "checkers/node/image"),
];

/// `sha256:<hex>` over the files sorted by path, each as `path \0 len(u64 BE) bytes`.
pub fn recipe_hash(recipe: &Recipe) -> String {
    hash_files(recipe.files)
}

fn hash_files(files: &[(&str, &[u8])]) -> String {
    let mut sorted = files.to_vec();
    sorted.sort_by_key(|(path, _)| *path);
    let mut digest = Sha256::new();
    for (path, bytes) in sorted {
        digest.update(path.as_bytes());
        digest.update([0u8]);
        digest.update((bytes.len() as u64).to_be_bytes());
        digest.update(bytes);
    }
    let hex: String = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

/// `<repo>:r-<first 12 hex of the recipe hash>`: the tag only an image built
/// from this exact recipe carries, so another version's `setup` re-tagging
/// `recipe.image` leaves this image findable.
pub fn recipe_tag(recipe: &Recipe) -> String {
    let hash = recipe_hash(recipe);
    let hex = hash.strip_prefix("sha256:").unwrap_or(&hash);
    format!(
        "{}:r-{}",
        crate::backend::image_repository(recipe.image),
        &hex[..12]
    )
}

/// Every tag `setup` gives a build of `recipe`: its plain image tag, then
/// [`recipe_tag`].
pub fn build_tags(recipe: &Recipe) -> [String; 2] {
    [recipe.image.to_owned(), recipe_tag(recipe)]
}

pub fn recipe_for(image: &str) -> Option<&'static Recipe> {
    RECIPES.iter().find(|recipe| recipe.image == image)
}

/// An uncompressed tar of the recipe files, mode 0644 and mtime 0.
pub fn build_context(recipe: &Recipe) -> std::io::Result<Vec<u8>> {
    let mut builder = tar::Builder::new(Vec::new());
    for (path, bytes) in recipe.files {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_mode(0o644);
        header.set_size(bytes.len() as u64);
        header.set_mtime(0);
        builder.append_data(&mut header, path, *bytes)?;
    }
    builder.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::path::Path;

    fn hash_files_on_disk(dir: &str) -> String {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
        let mut digest = Sha256::new();
        for name in ["Dockerfile", "package-lock.json", "package.json"] {
            let bytes = std::fs::read(root.join(name)).unwrap();
            digest.update(name.as_bytes());
            digest.update([0u8]);
            digest.update((bytes.len() as u64).to_be_bytes());
            digest.update(&bytes);
        }
        let hex: String = digest
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("sha256:{hex}")
    }

    #[test]
    fn recipe_hash_is_stable() {
        let recipe = recipe_for("contextaudit/node-candidate:1").unwrap();
        assert_eq!(
            recipe_hash(recipe),
            hash_files_on_disk("checkers/node/image")
        );
    }

    #[test]
    fn recipe_hash_changes_with_any_byte() {
        let base = Recipe {
            image: "x",
            files: &[("Dockerfile", b"FROM a\n"), ("package.json", b"{}")],
        };
        let changed = Recipe {
            image: "x",
            files: &[("Dockerfile", b"FROM b\n"), ("package.json", b"{}")],
        };
        let renamed = Recipe {
            image: "x",
            files: &[("Dockerfilf", b"FROM a\n"), ("package.json", b"{}")],
        };
        assert_ne!(recipe_hash(&base), recipe_hash(&changed));
        assert_ne!(recipe_hash(&base), recipe_hash(&renamed));
        for recipe in &RECIPES {
            let original = hash_files(recipe.files);
            for index in 0..recipe.files.len() {
                let mut edited: Vec<u8> = recipe.files[index].1.to_vec();
                let last = edited.len() - 1;
                edited[last] ^= 1;
                let mut files: Vec<(&str, &[u8])> = recipe.files.to_vec();
                files[index].1 = &edited;
                assert_ne!(original, hash_files(&files), "{}", recipe.files[index].0);
            }
        }
    }

    #[test]
    fn recipe_hash_does_not_depend_on_file_order() {
        let a = Recipe {
            image: "x",
            files: &[("Dockerfile", b"FROM a\n"), ("package.json", b"{}")],
        };
        let b = Recipe {
            image: "x",
            files: &[("package.json", b"{}"), ("Dockerfile", b"FROM a\n")],
        };
        assert_eq!(recipe_hash(&a), recipe_hash(&b));
    }

    #[test]
    fn recipe_hash_has_sha256_prefix_and_hex() {
        let hash = recipe_hash(&RECIPES[0]);
        let hex = hash.strip_prefix("sha256:").unwrap();
        assert_eq!(hex.len(), 64);
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
    }

    #[test]
    fn build_context_holds_exactly_the_recipe_files() {
        for recipe in &RECIPES {
            let bytes = build_context(recipe).unwrap();
            let mut archive = tar::Archive::new(bytes.as_slice());
            let mut seen = Vec::new();
            for entry in archive.entries().unwrap() {
                let mut entry = entry.unwrap();
                let header = entry.header();
                assert_eq!(header.entry_type(), tar::EntryType::Regular);
                assert_eq!(header.mode().unwrap(), 0o644);
                assert_eq!(header.mtime().unwrap(), 0);
                let path = entry.path().unwrap().to_string_lossy().into_owned();
                let mut contents = Vec::new();
                std::io::Read::read_to_end(&mut entry, &mut contents).unwrap();
                seen.push((path, contents));
            }
            let mut expected: Vec<(String, Vec<u8>)> = recipe
                .files
                .iter()
                .map(|(p, b)| ((*p).to_owned(), b.to_vec()))
                .collect();
            expected.sort();
            seen.sort();
            assert_eq!(seen, expected, "{}", recipe.image);
        }
    }

    #[test]
    fn every_recipe_embeds_the_three_files() {
        for recipe in &RECIPES {
            let mut names: Vec<&str> = recipe.files.iter().map(|(p, _)| *p).collect();
            names.sort();
            assert_eq!(names, ["Dockerfile", "package-lock.json", "package.json"]);
            assert!(recipe.files.iter().all(|(_, b)| !b.is_empty()));
        }
    }

    #[test]
    fn recipe_for_finds_each_tag() {
        for tag in [
            "contextaudit/claude-code:2.1.308",
            "contextaudit/opencode:2.1.3",
            "contextaudit/node-candidate:1",
        ] {
            assert_eq!(recipe_for(tag).unwrap().image, tag);
        }
        assert!(recipe_for("busybox:1.37").is_none());
    }

    #[test]
    fn recipe_tags_match_assistant_image_tags() {
        assert!(recipe_for(crate::assistant::claude_code::IMAGE_TAG).is_some());
        assert!(recipe_for(crate::assistant::opencode::IMAGE_TAG).is_some());
        assert_eq!(RECIPES[0].image, crate::assistant::claude_code::IMAGE_TAG);
        assert_eq!(RECIPES[1].image, crate::assistant::opencode::IMAGE_TAG);
    }

    // Catches two versions' builds sharing only the plain tag, so one hides the other.
    #[test]
    fn builds_get_the_plain_tag_and_a_recipe_specific_tag() {
        let recipe = recipe_for("contextaudit/node-candidate:1").unwrap();
        let hex = recipe_hash(recipe)["sha256:".len()..].to_owned();
        assert_eq!(
            build_tags(recipe),
            [
                "contextaudit/node-candidate:1".to_owned(),
                format!("contextaudit/node-candidate:r-{}", &hex[..12]),
            ]
        );
        let other = Recipe {
            image: "contextaudit/node-candidate:1",
            files: &[("Dockerfile", b"FROM other\n")],
        };
        assert_ne!(recipe_tag(&other), recipe_tag(recipe));
        for recipe in &RECIPES {
            let [plain, specific] = build_tags(recipe);
            assert_eq!(plain, recipe.image);
            assert_eq!(
                crate::backend::image_repository(&specific),
                crate::backend::image_repository(recipe.image)
            );
            assert_eq!(specific.rsplit_once(":r-").unwrap().1.len(), 12);
        }
    }

    #[test]
    fn recipe_label_is_namespaced() {
        assert_eq!(RECIPE_LABEL, "contextaudit.recipe");
    }
}
