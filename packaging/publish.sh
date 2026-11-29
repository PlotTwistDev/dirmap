#!/usr/bin/env bash
# Publishes a built release: R2 downloads, the two Workers, the website, then the in-app update
# notice, in that order (each step only after the one before it worked). The release workflow
# (.github/workflows/build.yml, job "publish") runs this after building; it can also be run by
# hand from the repository root on a computer where wrangler is signed in:
#
#   packaging/publish.sh <folder with the seven release files> [version]
#
# Settings, from the environment:
#   CLOUDFLARE_API_TOKEN, CLOUDFLARE_ACCOUNT_ID  for wrangler in CI (by hand, `wrangler login` does)
#   RELEASE_TOKEN       the licence Worker's RELEASE_TOKEN secret; without it the update notice is
#                       left for the admin site's Releases page
#   RELEASE_SUMMARY     optional one-line summary shown in the update notice
#   SKIP_WORKERS=1      don't deploy the Workers (e.g. their code didn't change)
#   SKIP_ANNOUNCE=1     upload and deploy, but don't announce in the app yet
#
# See licensing/SETUP.md, step 10c.
set -euo pipefail

dir=${1:?usage: packaging/publish.sh <folder with the release files> [version]}
dir=$(cd "$dir" && pwd)
repo=$(cd "$(dirname "$0")/.." && pwd)
cargo_version=$(grep -m1 '^version' "$repo/Cargo.toml" | cut -d'"' -f2)
version=${2:-$cargo_version}
version=${version#v}
if [ "$version" != "$cargo_version" ]; then
  echo "Version $version doesn't match Cargo.toml ($cargo_version): bump Cargo.toml first." >&2
  exit 1
fi
bucket=filescape-downloads
wrangler=(npx --yes wrangler@4)
step() { echo; echo "==> $*"; }

# object  file  content type  download name (latest)  download name (versioned)
files=(
  "windows|Filescape-windows-setup.exe|application/vnd.microsoft.portable-executable|Filescape-windows-setup.exe|Filescape-$version-windows-setup.exe"
  "windows-portable|Filescape-windows.zip|application/zip|Filescape-windows.zip|Filescape-$version-windows.zip"
  "macos|Filescape-macos.dmg|application/x-apple-diskimage|Filescape-macos.dmg|Filescape-$version-macos.dmg"
  "linux-appimage|Filescape-linux.AppImage|application/vnd.appimage|Filescape-linux.AppImage|Filescape-$version-linux.AppImage"
  "linux-deb|Filescape-linux.deb|application/vnd.debian.binary-package|filescape_amd64.deb|filescape_${version}_amd64.deb"
  "linux-rpm|Filescape-linux.rpm|application/x-rpm|filescape.x86_64.rpm|filescape-$version.x86_64.rpm"
  "linux|Filescape-linux.tar.gz|application/gzip|Filescape-linux.tar.gz|Filescape-$version-linux.tar.gz"
)

step "Checking the files for $version in $dir"
for f in "${files[@]}"; do
  IFS='|' read -r _ file _ _ _ <<<"$f"
  [ -s "$dir/$file" ] || { echo "Missing $file" >&2; exit 1; }
  echo "  $file  $(wc -c <"$dir/$file" | tr -d ' ') bytes"
done

size_of() { wc -c <"$1" | tr -d ' '; }
remote_size() { curl -sfI "$1" | tr -d '\r' | awk 'tolower($1)=="content-length:"{print $2}' | tail -1; }

# Versioned copies first (the account site's version list; never replaced afterwards), then
# latest/, which is what the website and the update notice hand out.
step "Uploading $version/ to R2"
for f in "${files[@]}"; do
  IFS='|' read -r key file ct _ vname <<<"$f"
  "${wrangler[@]}" r2 object put "$bucket/$version/$key" --file "$dir/$file" --ct "$ct" --cd "attachment; filename=$vname" --remote
done
step "Uploading latest/ to R2"
for f in "${files[@]}"; do
  IFS='|' read -r key file ct lname _ <<<"$f"
  "${wrangler[@]}" r2 object put "$bucket/latest/$key" --file "$dir/$file" --ct "$ct" --cd "attachment; filename=$lname" --cache-control "no-cache" --remote
done

step "Checking downloads.filescape.app serves the new files"
for f in "${files[@]}"; do
  IFS='|' read -r key file _ _ _ <<<"$f"
  want=$(size_of "$dir/$file")
  for path in "latest/$key" "$version/$key"; do
    got=$(remote_size "https://downloads.filescape.app/$path?check=$version" || true)
    if [ "$got" != "$want" ]; then
      echo "downloads.filescape.app/$path is $got bytes, expected $want" >&2
      exit 1
    fi
  done
  echo "  $key ok ($want bytes)"
done

if [ "${SKIP_WORKERS:-}" != "1" ]; then
  step "Downloads Worker (dl.filescape.app): migrations and deploy"
  (cd "$repo/licensing/downloads" && "${wrangler[@]}" d1 migrations apply filescape-downloads --remote && "${wrangler[@]}" deploy)
  step "Licence Worker (api, account, admin): migrations and deploy"
  (cd "$repo/licensing/worker" && "${wrangler[@]}" d1 migrations apply filescape-licences --remote && "${wrangler[@]}" deploy)
  loc=$(curl -sI https://dl.filescape.app/windows | tr -d '\r' | awk 'tolower($1)=="location:"{print $2}')
  case "$loc" in
    https://downloads.filescape.app/latest/windows*) echo "  dl.filescape.app ok" ;;
    *) echo "dl.filescape.app/windows sends people to '$loc'" >&2; exit 1 ;;
  esac
fi

step "Website (filescape.app)"
"${wrangler[@]}" pages deploy "$repo/licensing/site" --project-name filescape-site --branch main --commit-dirty=true
slug="version-${version//./-}"
for i in 1 2 3 4 5 6; do
  if curl -sf "https://filescape.app/whats-new?check=$version" | grep -q "id=\"$slug\""; then break; fi
  [ "$i" = 6 ] && { echo "filescape.app/whats-new doesn't show $version yet" >&2; exit 1; }
  sleep 10
done
echo "  filescape.app/whats-new shows $version"

released_at=$(cd "$repo" && git log -1 --format=%ct)
if [ "${SKIP_ANNOUNCE:-}" = "1" ] || [ -z "${RELEASE_TOKEN:-}" ]; then
  step "Not announced in the app"
  echo "  Announce it on https://admin.filescape.app/releases: version $version, release date $released_at,"
  echo "  release notes https://filescape.app/whats-new#$slug"
  exit 0
fi

step "Announcing $version in the app"
answer=$(curl -sS -w '\n%{http_code}' -X POST https://api.filescape.app/v1/admin/release \
  -H "Authorization: Bearer $RELEASE_TOKEN" \
  --data-urlencode "version=$version" \
  --data-urlencode "released_at=$released_at" \
  --data-urlencode "summary=${RELEASE_SUMMARY:-}" \
  --data-urlencode "notes_url=https://filescape.app/whats-new#$slug")
code=${answer##*$'\n'}
echo "  ${answer%$'\n'*}"
[ "$code" = 200 ] || { echo "The announcement was refused ($code)." >&2; exit 1; }
echo
echo "Filescape $version is published and announced."
