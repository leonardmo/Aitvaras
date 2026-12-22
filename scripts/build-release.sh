#!/bin/zsh
# Build Aitvaras (Release) and install to /Applications.
set -e
cd "$(dirname "$0")/.."
export DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer

xcodegen generate
xcodebuild -project Aitvaras.xcodeproj -scheme Aitvaras -configuration Release \
    -derivedDataPath .build/DerivedData -skipMacroValidation -skipPackagePluginValidation ARCHS=arm64 build | tail -3

APP=.build/DerivedData/Build/Products/Release/Aitvaras.app
if [ -d "$APP" ]; then
    # The new Mac app is called Aitvaras.app too. Never replace it.
    if [ -d /Applications/Aitvaras.app ]; then
        ours=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Contents/Info.plist")
        theirs=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' /Applications/Aitvaras.app/Contents/Info.plist 2>/dev/null || true)
        if [ "$ours" != "$theirs" ]; then
            echo "/Applications/Aitvaras.app is another app (${theirs:-unknown}), not this one ($ours). Move it away first; nothing was installed." >&2
            exit 1
        fi
    fi
    rm -rf /Applications/Aitvaras.app
    cp -R "$APP" /Applications/Aitvaras.app
    echo "Installed /Applications/Aitvaras.app"
else
    echo "Build product not found" >&2
    exit 1
fi
