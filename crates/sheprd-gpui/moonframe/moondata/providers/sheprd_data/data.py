"""Serve the Sheprd dashboard with Studio's local registry and consent store."""

import os
import sys
from contextlib import closing
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(Path(os.environ["MOONFRAME_ROOT"]).resolve() / "runtimes"))
# This public source must never inherit Studio's optional bearer-token bindings.
os.environ.pop("STUDIO_BINDINGS", None)

from moondata.provider import Registry, serve
from moondata.store import database_path


if __name__ == "__main__":
    path = ROOT / "sources.json"
    # Scope the SQLite cache to the profile, independent of Cargo's changing OUT_DIR.
    config = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config")
    database = database_path(config / "sheprd" / "moondata")
    with closing(Registry(path, database)) as registry:
        registry.request([], window=None)
        if "github" not in registry.packages.items:
            registry.manage({"install": (ROOT / "github.json").read_text(encoding="utf-8")})
        serve(registry, owner="dashboard")
