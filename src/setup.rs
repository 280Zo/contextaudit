//! `contextaudit setup`: builds the images from the recipes embedded in the
//! binary and pulls the registry images pinned by digest. Besides `pack add` and
//! `pack fetch securityeval`, the only command that uses the network.

use std::io::Write;

use crate::backend::Backend;
use crate::backend::docker::DockerBackend;
use crate::cli::{SetupArgs, SetupAssistant};
use crate::error::{BackendError, RunError};
use crate::recipe::{Recipe, recipe_for, recipe_hash};

const NODE_CANDIDATE: &str = "contextaudit/node-candidate:1";

/// One thing setup does.
#[derive(Debug)]
pub enum SetupStep {
    /// Build this recipe, unless its tag already carries the recipe's label.
    Build(&'static Recipe),
    /// Pull this image, pinned by digest, unless it is already present.
    Pull(String),
}

/// The steps for `args`: a build for each chosen assistant (both when none is
/// chosen) and for the Node candidate image, then a pull of the relay image and
/// of every digest-pinned image in `pack_images`, each once, in order.
pub fn plan(args: &SetupArgs, pack_images: &[String]) -> Vec<SetupStep> {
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
    let mut pulls: Vec<String> = Vec::new();
    for image in
        std::iter::once(crate::network::RELAY_IMAGE).chain(pack_images.iter().map(String::as_str))
    {
        if is_pinned(image) && !pulls.iter().any(|seen| seen == image) {
            pulls.push(image.to_owned());
        }
    }
    steps.extend(pulls.into_iter().map(SetupStep::Pull));
    steps
}

/// `name@sha256:<64 hex>`: an image setup can pull by digest.
fn is_pinned(image: &str) -> bool {
    crate::backend::docker::pinned_from_reference(image).is_ok()
}

/// Runs setup, printing one line per step to `out`. Refuses with a usage error
/// before any step when Docker is not available.
pub async fn run(args: &SetupArgs, out: &mut dyn Write) -> Result<(), RunError> {
    let steps = plan(args, &[]);
    say(
        out,
        "Setup uses Docker and downloads base images and npm packages from the network.",
    )?;
    let docker = DockerBackend::new("setup", 0);
    if let Err(error) = docker.check_available().await {
        return Err(RunError::Usage(format!(
            "{error}. contextaudit setup needs Docker: start it (or set DOCKER_HOST) and run setup again"
        )));
    }
    for step in &steps {
        match step {
            SetupStep::Build(recipe) => build(&docker, recipe, out).await?,
            SetupStep::Pull(image) => {
                if docker.has_pinned_image(image).await? {
                    say(out, &format!("{image} is already present"))?;
                } else {
                    say(out, &format!("Pulling {image}"))?;
                    docker.pull_pinned(image).await?;
                    say(out, &format!("Pulled {image}"))?;
                }
            }
        }
    }
    say(out, "Setup finished.")
}

/// Builds `recipe` unless its tag already carries the right label, then
/// confirms the label on what was built.
async fn build(
    docker: &DockerBackend,
    recipe: &Recipe,
    out: &mut dyn Write,
) -> Result<(), RunError> {
    let hash = recipe_hash(recipe);
    match docker.resolve_recipe_image(recipe.image, &hash).await {
        Ok(_) => {
            return say(
                out,
                &format!("{} is already built from this recipe", recipe.image),
            );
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
    say(out, &format!("Built {}", recipe.image))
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
