#!/bin/sh
set -eu

repo="geniestardaimon/LAT"
version="${1:-latest}"

os="$(uname -s)"
arch="$(uname -m)"

case "$os" in
  Linux)
    case "$arch" in
      x86_64 | amd64) target="x86_64-unknown-linux-musl" ;;
      *) echo "Unsupported Linux architecture: $arch (build from source)" >&2; exit 1 ;;
    esac
    ;;
  Darwin)
    case "$arch" in
      arm64 | aarch64) target="aarch64-apple-darwin" ;;
      x86_64) target="x86_64-apple-darwin" ;;
      *) echo "Unsupported macOS architecture: $arch" >&2; exit 1 ;;
    esac
    ;;
  *)
    echo "Unsupported operating system: $os (Windows: use scripts/install.ps1)" >&2
    exit 1
    ;;
esac

if [ "$version" = "latest" ]; then
  api="https://api.github.com/repos/$repo/releases/latest"
else
  api="https://api.github.com/repos/$repo/releases/tags/v$(echo "$version" | sed 's/^v//')"
fi

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$2" "$1"
  else
    echo "curl or wget is required" >&2
    exit 1
  fi
}

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "Resolving $api"
fetch "$api" "$tmp/release.json"
tag="$(sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' "$tmp/release.json" | head -n 1)"
if [ -z "$tag" ]; then
  echo "Could not read the release metadata" >&2
  exit 1
fi
release_version="$(echo "$tag" | sed 's/^v//')"
name="lat-$release_version-$target"

url="https://github.com/$repo/releases/download/$tag/$name.tar.gz"
sums="https://github.com/$repo/releases/download/$tag/SHA256SUMS"
echo "Downloading $name.tar.gz ($tag)"
fetch "$sums" "$tmp/SHA256SUMS"
fetch "$url" "$tmp/$name.tar.gz"

expected="$(grep " $name.tar.gz$" "$tmp/SHA256SUMS" | awk '{print $1}' | head -n 1)"
if [ -z "$expected" ]; then
  echo "The release has no checksum for $name.tar.gz" >&2
  exit 1
fi
if command -v sha256sum >/dev/null 2>&1; then
  actual="$(sha256sum "$tmp/$name.tar.gz" | awk '{print $1}')"
else
  actual="$(shasum -a 256 "$tmp/$name.tar.gz" | awk '{print $1}')"
fi
if [ "$expected" != "$actual" ]; then
  echo "Checksum mismatch for $name.tar.gz" >&2
  exit 1
fi

if [ "${LAT_SKIP_ATTESTATION:-0}" != "1" ]; then
  if command -v gh >/dev/null 2>&1; then
    digest="$(gh api "repos/$repo/commits/$tag" --jq .sha 2>/dev/null || true)"
    verified=0
    if [ -n "$digest" ]; then
      if gh attestation verify "$tmp/$name.tar.gz" --repo "$repo" \
        --signer-workflow "$repo/.github/workflows/release.yml" \
        --source-digest "$digest" >/dev/null 2>&1; then
        verified=1
      fi
    else
      if gh attestation verify "$tmp/$name.tar.gz" --repo "$repo" \
        --signer-workflow "$repo/.github/workflows/release.yml" >/dev/null 2>&1; then
        verified=1
      fi
    fi
    if [ "$verified" != "1" ]; then
      echo "Build attestation verification failed for $name.tar.gz" >&2
      exit 1
    fi
  else
    echo "Note: install the GitHub CLI (gh) to verify the build attestation." >&2
  fi
fi

mkdir -p "$tmp/unpacked"
if tar -tvzf "$tmp/$name.tar.gz" | grep -Eq '^[lh]'; then
    echo "the archive contains links; refusing to extract it" >&2
    exit 1
fi
if tar -tzf "$tmp/$name.tar.gz" | grep -Eq '(^/|(^|/)\.\.(/|$))'; then
  echo "The archive contains unsafe paths" >&2
  exit 1
fi
if tar -tzf "$tmp/$name.tar.gz" | grep -Ev "^$name/(|lat|README\.md|LICENSE-MIT|LICENSE-APACHE|SECURITY\.md)$" >/dev/null; then
  echo "The archive contains unexpected entries" >&2
  exit 1
fi
tar -xzf "$tmp/$name.tar.gz" -C "$tmp/unpacked"
if [ ! -f "$tmp/unpacked/$name/lat" ]; then
  echo "The archive does not contain $name/lat" >&2
  exit 1
fi
install_dir="${INSTALL_DIR:-$HOME/.local/bin}"
mkdir -p "$install_dir"
install -m 755 "$tmp/unpacked/$name/lat" "$install_dir/lat"
echo "Installed $("$install_dir/lat" --version) to $install_dir/lat"
case ":$PATH:" in
  *":$install_dir:"*) ;;
  *) echo "Add $install_dir to PATH to run lat from anywhere." ;;
esac
