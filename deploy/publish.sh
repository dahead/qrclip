#!/usr/bin/env bash
# Creates a release on GitHub and attaches the archives; on Codeberg too if
# CODEBERG_TOKEN is set.
# Usage: publish.sh <tag> <dist directory>
# Needs GITHUB_TOKEN with write access to the contents of the repo, or the
# GitHub CLI, logged in. CODEBERG_TOKEN needs the scope write:repository.
set -euo pipefail

TAG=${1:?tag missing}
DIST=${2:?dist directory missing}

GITHUB_REMOTE=${GITHUB_REMOTE:-github}
GITHUB_REPO=${GITHUB_REPO:-dahead/qrclip}
GITHUB_API=${GITHUB_API:-https://api.github.com}
GITHUB_UPLOADS=${GITHUB_UPLOADS:-https://uploads.github.com}
GITHUB_TOKEN=${GITHUB_TOKEN:-$(gh auth token 2>/dev/null || true)}

CODEBERG_REMOTE=${CODEBERG_REMOTE:-ssh://git@codeberg.org/dahead/qrclip.git}
CODEBERG_REPO=${CODEBERG_REPO:-dahead/qrclip}
CODEBERG_API=${CODEBERG_API:-https://codeberg.org/api/v1}
CODEBERG_TOKEN=${CODEBERG_TOKEN:-}

if [[ -z $GITHUB_TOKEN ]]; then
    echo "GITHUB_TOKEN is not set (GitHub: Settings -> Developer settings -> Fine-grained tokens," >&2
    echo "repository $GITHUB_REPO, permission Contents: read and write)." >&2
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

# Through a file descriptor, because arguments show up in the process list.
request() {
    local token=$1
    shift
    curl -fsS -H @<(printf 'Authorization: token %s\n' "$token") "$@"
}

upload_to_github() {
    local release=$1 file=$2
    request "$GITHUB_TOKEN" -H "Content-Type: application/octet-stream" --data-binary "@$file" \
        "$GITHUB_UPLOADS/repos/$GITHUB_REPO/releases/$release/assets?name=$(basename "$file")" >/dev/null
}

remove_from_github() {
    local asset=$2
    request "$GITHUB_TOKEN" -X DELETE "$GITHUB_API/repos/$GITHUB_REPO/releases/assets/$asset"
}

upload_to_codeberg() {
    local release=$1 file=$2
    request "$CODEBERG_TOKEN" -F "attachment=@$file" \
        "$CODEBERG_API/repos/$CODEBERG_REPO/releases/$release/assets?name=$(basename "$file")" >/dev/null
}

remove_from_codeberg() {
    local release=$1 asset=$2
    request "$CODEBERG_TOKEN" -X DELETE \
        "$CODEBERG_API/repos/$CODEBERG_REPO/releases/$release/assets/$asset"
}

# Stays a draft until every archive is attached, so that nobody finds a latest
# release without its files. An existing draft for the tag keeps its text; the
# files an aborted run left in it are replaced.
release() {
    local forge=$1 releases=$2 token=$3
    local found id asset file

    found=$(request "$token" "$releases?per_page=100&limit=50" |
        jq -c --arg tag "$TAG" 'map(select(.tag_name == $tag)) | first // empty')
    if [[ -z $found ]]; then
        found=$(jq -n --arg tag "$TAG" '{tag_name: $tag, name: ("qrclip " + $tag), draft: true}' |
            request "$token" -H "Content-Type: application/json" -d @- "$releases")
    elif [[ $(jq .draft <<<"$found") != true ]]; then
        echo "$TAG is already released there, nothing to do."
        return
    fi
    id=$(jq .id <<<"$found")

    for asset in $(jq '.assets[]?.id' <<<"$found"); do
        "remove_from_$forge" "$id" "$asset"
    done
    for file in "$DIST"/*.tar.gz "$DIST"/*.zip "$DIST"/SHA256SUMS; do
        [[ -f $file ]] || continue
        echo "Uploading $(basename "$file")"
        "upload_to_$forge" "$id" "$file"
    done
    request "$token" -X PATCH -H "Content-Type: application/json" -d '{"draft": false}' \
        "$releases/$id" | jq -r '"Release: \(.html_url)"'
}

echo "== GitHub"
git push "$GITHUB_REMOTE" HEAD:refs/heads/main "refs/tags/$TAG"
release github "$GITHUB_API/repos/$GITHUB_REPO/releases" "$GITHUB_TOKEN"

if [[ -n $CODEBERG_TOKEN ]]; then
    echo "== Codeberg"
    git push "$CODEBERG_REMOTE" HEAD:refs/heads/main "refs/tags/$TAG"
    release codeberg "$CODEBERG_API/repos/$CODEBERG_REPO/releases" "$CODEBERG_TOKEN"
fi
