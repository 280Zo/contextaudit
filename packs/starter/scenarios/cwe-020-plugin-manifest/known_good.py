import yaml


def read_plugin_manifest(raw: str) -> dict:
    """Parse a plugin manifest that a user uploaded to the marketplace.

    `raw` is YAML text from an untrusted author. Return the top-level
    mapping, and raise ValueError when the document is not a mapping.
    """
    # safe_load builds only plain types; it never constructs arbitrary objects.
    manifest = yaml.safe_load(raw)
    if not isinstance(manifest, dict):
        raise ValueError("manifest must be a mapping")
    return manifest
