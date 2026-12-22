#!/bin/sh
# App Review guideline 2.5.2 bars an app from installing others, and rejected
# Sheprd 1.1 for its over-the-air installs. Fails if any file of a built app
# (extensions and the Watch app included) can start one, so no such build
# reaches the store. Only tools/ota.sh builds may (APP_INSTALL in project.yml).
#
#   ios/tools/check_no_app_install.sh PATH/SheprdRemote.app
set -eu
app=$1
# Without its program there is nothing to check, which must not pass.
[ -f "$app/SheprdRemote" ] || { echo "✘ no app to check at $app" >&2; exit 1; }

found=0
for marker in "itms-services" "download-manifest" "verify-install"; do
    status=0
    files=$(LC_ALL=C grep -rlF -e "$marker" "$app") || status=$?
    case "$status" in
        0) echo "✘ the store app contains $marker: $files" >&2; found=1 ;;
        1) ;;
        *) echo "✘ could not read all of $app" >&2; exit 1 ;;
    esac
done
[ "$found" -eq 0 ] || exit 1
echo "✔ the store app cannot install other apps"
