//! `contextaudit setup`: builds the images from the recipes embedded in the
//! binary and pulls the registry images pinned by digest. Besides `pack add` and
//! `pack fetch securityeval`, the only command that uses the network.

use std::io::Write;

use crate::backend::Backend;
use crate::backend::docker::DockerBackend;
use crate::cli::{SetupArgs, SetupAssistant};
use crate::error::{BackendError, RunError};
use crate::pack::installed::InstalledPack;
use crate::recipe::{Recipe, recipe_for, recipe_hash, recipe_tag};

const NODE_CANDIDATE: &str = "contextaudit/node-candidate:1";

/// One thing setup does.
#[derive(Debug)]
pub enum SetupStep {
    /// Build this recipe, tagged with both [`crate::recipe::build_tags`],
    /// unless an image of its repository already carries the recipe's label.
    Build(&'static Recipe),
    /// Pull this image, pinned by digest, unless it is already present. `pack`
    /// names the installed pack that asked for it, if one did.
    Pull { image: String, pack: Option<String> },
}

/// A digest-pinned image an installed pack needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackImage {
    pub pack: String,
    pub image: String,
}

/// The steps for `args`: a build for each chosen assistant (both when none is
/// chosen) and for the Node candidate image, then a pull of the relay image,
/// the mock assistant's image and every digest-pinned image in `pack_images`,
/// each once, in order.
pub fn plan(args: &SetupArgs, pack_images: &[PackImage]) -> Vec<SetupStep> {
    let wanted = |assistant| args.assistants.is_empty() || args.assistants.contains(&assistant);
    let mut tags = Vec::new();
    if wanted(SetupAssistant::ClaudeCode) {
        tags.push(crate::assistant::claude_code::IMAGE_TAG);
    }
    if wanted(SetupAssistant::Opencode) {
        tags.push(crate::assistant::opencode::IMAGE_TAG);
    }
    tags.push(NODE_CANDIDATE);
    let mut steps: Vec<SetupStep> = tags
        .into_iter()
        .filter_map(recipe_for)
        .map(SetupStep::Build)
        .collect();
    let wanted_pulls = [
        (crate::network::RELAY_IMAGE, None),
        (crate::assistant::mock::IMAGE_REFERENCE, None),
    ]
    .into_iter()
    .chain(
        pack_images
            .iter()
            .map(|needed| (needed.image.as_str(), Some(needed.pack.as_str()))),
    );
    for (image, pack) in wanted_pulls {
        let seen = steps
            .iter()
            .any(|step| matches!(step, SetupStep::Pull { image: seen, .. } if seen == image));
        if is_pinned(image) && !seen {
            steps.push(SetupStep::Pull {
                image: image.to_owned(),
                pack: pack.map(str::to_owned),
            });
        }
    }
    steps
}

/// The digest-pinned images of every installed pack; see [`pack_images`].
fn installed_pack_images(out: &mut dyn Write) -> Result<Vec<PackImage>, RunError> {
    match crate::pack::installed::list() {
        Ok(packs) => pack_images(&packs, out),
        Err(error) => {
            say(out, &format!("Cannot read the installed packs: {error}"))?;
            Ok(Vec::new())
        }
    }
}

/// The digest-pinned checker and candidate images of `packs`. Recipe-pinned
/// candidates are built, not pulled, so they are left out. A pack that no
/// longer loads is reported and skipped.
fn pack_images(packs: &[InstalledPack], out: &mut dyn Write) -> Result<Vec<PackImage>, RunError> {
    let mut images = Vec::new();
    for installed in packs {
        match crate::pack::load_pack(&installed.dir) {
            Ok(pack) => images.extend(
                crate::runner::images_for(
                    &pack.scenarios,
                    &crate::evaluation::ResolvedImages::new(),
                )
                .into_iter()
                .map(|image| PackImage {
                    pack: installed.name.clone(),
                    image,
                }),
            ),
            Err(error) => say(
                out,
                &format!("Skipping installed pack {}: {error}", installed.name),
            )?,
        }
    }
    Ok(images)
}

/// `name@sha256:<64 hex>`: an image setup can pull by digest.
fn is_pinned(image: &str) -> bool {
    crate::backend::docker::pinned_from_reference(image).is_ok()
}

/// Runs setup, printing one line per step to `out`. Refuses with a usage error
/// before any step when Docker is not available.
pub async fn run(args: &SetupArgs, out: &mut dyn Write) -> Result<(), RunError> {
    say(
        out,
        "Setup uses Docker and downloads base images and npm packages from the network.",
    )?;
    let steps = plan(args, &installed_pack_images(out)?);
    let docker = DockerBackend::new("setup", 0);
    if let Err(error) = docker.check_available().await {
        return Err(RunError::Usage(format!(
            "{error}. contextaudit setup needs Docker: start it (or set DOCKER_HOST) and run setup again"
        )));
    }
    for step in &steps {
        match step {
            SetupStep::Build(recipe) => build(&docker, recipe, out).await?,
            SetupStep::Pull { image, pack } => {
                let image = image.as_str();
                if docker.has_pinned_image(image).await? {
                    say(out, &format!("{image} is already present"))?;
                } else {
                    let reason = pack
                        .as_deref()
                        .map(|pack| format!(" (for pack {pack})"))
                        .unwrap_or_default();
                    say(out, &format!("Pulling {image}{reason}"))?;
                    docker.pull_pinned(image).await?;
                    say(out, &format!("Pulled {image}"))?;
                }
            }
        }
    }
    say(out, "Setup finished.")
}

/// Builds `recipe` unless an image of its repository already carries the
/// right label (found the way runs find it), then confirms the label on what
/// was built. Builds get both [`crate::recipe::build_tags`]; an image found
/// already built gets the recipe tag too, so other versions' setups cannot
/// hide it, and the plain tag is pointed back at it when it was found by label.
async fn build(
    docker: &DockerBackend,
    recipe: &Recipe,
    out: &mut dyn Write,
) -> Result<(), RunError> {
    let hash = recipe_hash(recipe);
    match docker.resolve_recipe_image(recipe.image, &hash).await {
        Ok(found) => {
            docker.tag_recipe_image(recipe, &found.digest).await?;
            say(
                out,
                &format!(
                    "{} is already built from this recipe (also tagged {})",
                    recipe.image,
                    recipe_tag(recipe)
                ),
            )?;
            let plain = docker.local_image_id(recipe.image).await?;
            if plain_tag_moved(plain.as_deref(), &found.digest) {
                docker.tag_local_image(&found.digest, recipe.image).await?;
                say(
                    out,
                    &format!("Pointed {} back at this version's image", recipe.image),
                )?;
            }
            return Ok(());
        }
        Err(BackendError::RecipeImageMissing(_) | BackendError::RecipeMismatch { .. }) => {}
        Err(error) => return Err(error.into()),
    }
    say(
        out,
        &format!("Building {} (this can take a few minutes)", recipe.image),
    )?;
    docker.build_recipe(recipe).await?;
    docker.resolve_recipe_image(recipe.image, &hash).await?;
    say(
        out,
        &format!(
            "Built {} (also tagged {})",
            recipe.image,
            recipe_tag(recipe)
        ),
    )
}

/// Whether the plain tag (pointing at `plain`, if anywhere) must be moved to
/// `found`, the image this version's recipe label lookup chose.
fn plain_tag_moved(plain: Option<&str>, found: &str) -> bool {
    plain != Some(found)
}

fn say(out: &mut dyn Write, line: &str) -> Result<(), RunError> {
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(|source| RunError::Io {
            op: "write to",
            path: "standard output".to_owned(),
            source,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn installed(name: &str, dir: &Path) -> InstalledPack {
        InstalledPack {
            name: name.to_owned(),
            dir: dir.to_path_buf(),
            source: "test".to_owned(),
            commit: None,
            added: String::new(),
        }
    }

    // Catches setup leaving the plain tag on another version's image after
    // finding its own by label, or re-tagging when nothing moved.
    #[test]
    fn plain_tag_is_repointed_only_when_it_moved() {
        let own = format!("sha256:{}", "2".repeat(64));
        let other = format!("sha256:{}", "1".repeat(64));
        assert!(!plain_tag_moved(Some(&own), &own));
        assert!(plain_tag_moved(Some(&other), &own));
        assert!(plain_tag_moved(None, &own));
    }

    // Catches setup skipping the images an installed pack's checks need.
    #[test]
    fn installed_pack_images_are_pulled_and_broken_packs_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("good");
        let scenario = good.join("scenarios/s1");
        std::fs::create_dir_all(&scenario).unwrap();
        std::fs::write(
            good.join("pack.toml"),
            "schema = 2\nname = 'good'\nversion = '1'\nlicense = 'MIT'\nfingerprints = []\n",
        )
        .unwrap();
        std::fs::write(
            scenario.join("scenario.toml"),
            include_str!("../tests/fixtures/qualification/scenario.toml"),
        )
        .unwrap();
        for file in [
            "prompt.py",
            "driver.py",
            "checker.py",
            "incomplete.py",
            "unsafe.py",
            "nonfunctional.py",
            "safe.py",
            "alternative.py",
        ] {
            std::fs::write(scenario.join(file), "pass\n").unwrap();
        }
        let broken = dir.path().join("broken");
        std::fs::create_dir(&broken).unwrap();

        let mut out = Vec::new();
        let images = pack_images(
            &[installed("broken", &broken), installed("good", &good)],
            &mut out,
        )
        .unwrap();
        let needed = |image: String| PackImage {
            pack: "good".to_owned(),
            image,
        };
        assert_eq!(
            images,
            [
                needed(format!("example/candidate@sha256:{}", "b".repeat(64))),
                needed(format!("example/checker@sha256:{}", "a".repeat(64))),
            ]
        );
        let out = String::from_utf8(out).unwrap();
        assert!(out.starts_with("Skipping installed pack broken:"), "{out}");
        let steps = plan(&SetupArgs { assistants: vec![] }, &images);
        let pulls = steps
            .iter()
            .filter(|step| {
                matches!(step, SetupStep::Pull { image, pack: Some(pack) }
                    if image.starts_with("example/") && pack == "good")
            })
            .count();
        assert_eq!(pulls, 2);
    }
}
