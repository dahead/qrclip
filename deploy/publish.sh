#!/usr/bin/env bash
# Creates a release on Codeberg (Forgejo API) and attaches the archives.
# Usage: publish.sh <tag> <dist directory>
# Needs CODEBERG_TOKEN with write access to the repo (scope write:repository).
set -euo pipefail

TAG=${1:?tag missing}
DIST=${2:?dist directory missing}
API=${CODEBERG_API:-https://codeberg.org/api/v1}
REPO=${CODEBERG_REPO:-dahead/QR-Clip}

if [[ -z ${CODEBERG_TOKEN:-} ]]; then
    echo "CODEBERG_TOKEN is not set (Codeberg: Settings -> Applications)." >&2
    exit 1
fi

# A release must match exactly the state the archives were built from.
if [[ -n $(git status --porcelain --untracked-files=no) ]]; then
    echo "Working tree has uncommitted changes, aborting." >&2
    exit 1
fi

if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
    if [[ $(git rev-list -n1 "$TAG") != $(git rev-parse HEAD) ]]; then
        echo "Tag $TAG already exists and does not point to HEAD. Bump the version in Cargo.toml." >&2
        exit 1
    fi
else
    git tag -a "$TAG" -m "qrclip $TAG"
fi
git push origin HEAD "$TAG"

auth=(-H "Authorization: token $CODEBERG_TOKEN")

# Reuse an existing release for the tag, so an aborted run can be repeated.
release_id=$(curl -fsS "${auth[@]}" "$API/repos/$REPO/releases/tags/$TAG" 2>/dev/null | jq -r '.id // empty' || true)
if [[ -z $release_id ]]; then
    body=$(jq -n --arg tag "$TAG" '{tag_name: $tag, name: ("qrclip " + $tag), draft: false, prerelease: false}')
    release_id=$(curl -fsS "${auth[@]}" -H "Content-Type: application/json" \
        -d "$body" "$API/repos/$REPO/releases" | jq -r '.id')
fi

for file in "$DIST"/*.tar.gz "$DIST"/*.zip "$DIST"/SHA256SUMS; do
    [[ -f $file ]] || continue
    name=$(basename "$file")
    echo "Uploading $name"
    curl -fsS "${auth[@]}" -F "attachment=@$file" \
        "$API/repos/$REPO/releases/$release_id/assets?name=$name" >/dev/null
done

echo "Release: https://codeberg.org/$REPO/releases/tag/$TAG"
