#!/usr/bin/env bash
# Legt ein Release auf Codeberg (Forgejo-API) an und haengt die Archive an.
# Aufruf: publish.sh <tag> <dist-verzeichnis>
# Braucht CODEBERG_TOKEN mit Schreibrecht auf das Repo (Scope write:repository).
set -euo pipefail

TAG=${1:?Tag fehlt}
DIST=${2:?Dist-Verzeichnis fehlt}
API=${CODEBERG_API:-https://codeberg.org/api/v1}
REPO=${CODEBERG_REPO:-dahead/QR-Clip}

if [[ -z ${CODEBERG_TOKEN:-} ]]; then
    echo "CODEBERG_TOKEN ist nicht gesetzt (Codeberg: Einstellungen -> Anwendungen)." >&2
    exit 1
fi

# Ein Release muss genau dem Stand entsprechen, aus dem die Archive gebaut wurden.
if [[ -n $(git status --porcelain --untracked-files=no) ]]; then
    echo "Arbeitsverzeichnis hat uncommittete Aenderungen, Abbruch." >&2
    exit 1
fi

if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
    if [[ $(git rev-list -n1 "$TAG") != $(git rev-parse HEAD) ]]; then
        echo "Tag $TAG existiert schon und zeigt nicht auf HEAD. Version in Cargo.toml erhoehen." >&2
        exit 1
    fi
else
    git tag -a "$TAG" -m "qrclip $TAG"
fi
git push origin HEAD "$TAG"

auth=(-H "Authorization: token $CODEBERG_TOKEN")

# Vorhandenes Release zum Tag wiederverwenden, damit ein abgebrochener Lauf wiederholbar ist.
release_id=$(curl -fsS "${auth[@]}" "$API/repos/$REPO/releases/tags/$TAG" 2>/dev/null | jq -r '.id // empty' || true)
if [[ -z $release_id ]]; then
    body=$(jq -n --arg tag "$TAG" '{tag_name: $tag, name: ("qrclip " + $tag), draft: false, prerelease: false}')
    release_id=$(curl -fsS "${auth[@]}" -H "Content-Type: application/json" \
        -d "$body" "$API/repos/$REPO/releases" | jq -r '.id')
fi

for file in "$DIST"/*.tar.gz "$DIST"/*.zip "$DIST"/SHA256SUMS; do
    [[ -f $file ]] || continue
    name=$(basename "$file")
    echo "Lade $name hoch"
    curl -fsS "${auth[@]}" -F "attachment=@$file" \
        "$API/repos/$REPO/releases/$release_id/assets?name=$name" >/dev/null
done

echo "Release: https://codeberg.org/$REPO/releases/tag/$TAG"
