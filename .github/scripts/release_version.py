"""Select a stable release tag while the release workflow holds the queue."""
import os
import re
import subprocess
import tomllib
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen

STABLE = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def version(tag):
    match = STABLE.fullmatch(tag)
    if not match:
        raise ValueError(f"Expected vMAJOR.MINOR.PATCH, got {tag!r}")
    return tuple(map(int, match.groups()))


def select_tag(package, tags, at_head, requested=None):
    # Reuse a commit's tag on retries, including a failed manual tag release.
    if requested:
        version(requested)
        if requested not in at_head:
            raise ValueError(f"{requested} does not point to the checked-out commit")
        return requested
    existing = [tag for tag in at_head if STABLE.fullmatch(tag)]
    if existing:
        return max(existing, key=version)

    floor = version(f"v{package}")
    latest = max((version(tag) for tag in tags if STABLE.fullmatch(tag)), default=None)
    if latest is None or latest < floor:
        return f"v{package}"
    major, minor, patch = latest
    return f"v{major}.{minor}.{patch + 1}"


def published(tag):
    url = f"{os.environ['GITHUB_API_URL']}/repos/{os.environ['GITHUB_REPOSITORY']}/releases/tags/{tag}"
    request = Request(url, headers={"Authorization": f"Bearer {os.environ['GH_TOKEN']}"})
    try:
        with urlopen(request, timeout=20):
            return True
    except HTTPError as error:
        if error.code != 404:
            raise
        return False


def main():
    package = tomllib.loads(Path("Cargo.toml").read_text())["package"]["version"]
    tags = subprocess.check_output(["git", "tag", "--list"], text=True).splitlines()
    at_head = subprocess.check_output(["git", "tag", "--points-at", "HEAD"], text=True).splitlines()
    requested = os.environ["GITHUB_REF_NAME"] if os.environ["GITHUB_REF_TYPE"] == "tag" else None
    tag = select_tag(package, tags, at_head, requested)
    if tag in at_head and published(tag):
        print(f"{tag} already has a release. Skipping this commit.")
        return
    print(f"Building {tag}")
    with open(os.environ["GITHUB_OUTPUT"], "a") as output:
        print(f"tag={tag}", file=output)


if __name__ == "__main__":
    main()
