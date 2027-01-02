#!/bin/zsh
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
ROOT="$(cd "$(dirname "$0")" && pwd)"
APP_NAME="Tını.app"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT/Cargo.toml" | head -1)"
INSTALL_BUNDLE="/Applications/$APP_NAME"
TMP_DIR="$ROOT/.build_macos_tmp"
APP_BUNDLE="$TMP_DIR/$APP_NAME"

cd "$ROOT"
if [[ "${1:-}" != "--skip-build" ]]; then
    cargo build --release
fi

rm -rf "$TMP_DIR" "$APP_BUNDLE"
mkdir -p "$TMP_DIR/AppIcon.iconset" "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

# Generate authentic Tını AppIcon.icns (crimson #FF0033 squircle with 3 white sound bars from mark.rs)
swift - "$TMP_DIR/AppIcon.iconset" <<'EOF'
import AppKit

let outDir = URL(fileURLWithPath: CommandLine.arguments[1])

func renderIcon(px: Int) -> Data {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: px,
        pixelsHigh: px,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    )!
    NSGraphicsContext.saveGraphicsState()
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!
    NSGraphicsContext.current = ctx
    ctx.imageInterpolation = .high

    let s = CGFloat(px)
    let pad = s * 0.095
    let rect = NSRect(x: pad, y: pad, width: s - pad * 2, height: s - pad * 2)
    let sq = NSBezierPath(roundedRect: rect, xRadius: rect.width * 0.225, yRadius: rect.height * 0.225)

    // Authentic Tını crimson (#FF0033) rich gradient squircle
    let bg = NSGradient(colors: [
        NSColor(calibratedRed: 1.0, green: 0.05, blue: 0.24, alpha: 1.0),
        NSColor(calibratedRed: 0.88, green: 0.0, blue: 0.17, alpha: 1.0),
        NSColor(calibratedRed: 0.68, green: 0.0, blue: 0.15, alpha: 1.0)
    ])!
    bg.draw(in: sq, angle: -52)

    // Subtle specular rim
    NSColor(calibratedWhite: 1.0, alpha: 0.22).setStroke()
    sq.lineWidth = max(1.0, s * 0.012)
    sq.stroke()

    // Exact 3 audio bars from src/mark.rs
    let bars: [(CGFloat, CGFloat)] = [(0.328, 0.145), (0.5, 0.25), (0.672, 0.195)]
    let barW = s * 0.088
    NSColor.white.setFill()
    for (cx, halfH) in bars {
        let barH = halfH * 2.0 * s
        let br = NSRect(
            x: cx * s - barW * 0.5,
            y: (s - barH) * 0.5,
            width: barW,
            height: barH
        )
        let bp = NSBezierPath(roundedRect: br, xRadius: barW * 0.45, yRadius: barW * 0.45)
        bp.fill()
    }

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

let sizes: [(String, Int)] = [
    ("icon_16x16.png", 16), ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32), ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128), ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256), ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512), ("icon_512x512@2x.png", 1024)
]
for (name, px) in sizes {
    try renderIcon(px: px).write(to: outDir.appendingPathComponent(name))
}
EOF

iconutil -c icns "$TMP_DIR/AppIcon.iconset" -o "$APP_BUNDLE/Contents/Resources/AppIcon.icns"

cat > "$APP_BUNDLE/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>tr</string>
    <key>CFBundleDisplayName</key>
    <string>Tını</string>
    <key>CFBundleExecutable</key>
    <string>tini</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.tini.app</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Tını</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleVersion</key>
    <string>$VERSION</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
</dict>
</plist>
PLIST

cp "$ROOT/target/release/tini" "$APP_BUNDLE/Contents/MacOS/tini"
chmod +x "$APP_BUNDLE/Contents/MacOS/tini"

SIGN_ID=$(security find-identity -v -p codesigning | awk -F'"' '/Apple Development:/ {print $2; exit}')
if [[ -n "${SIGN_ID:-}" ]]; then
    codesign --force --deep --sign "$SIGN_ID" "$APP_BUNDLE"
else
    codesign --force --deep --sign - "$APP_BUNDLE"
fi
codesign --verify "$APP_BUNDLE"

pkill -x tini 2>/dev/null || true
sleep 0.3
rm -rf "$INSTALL_BUNDLE"
cp -R "$APP_BUNDLE" "$INSTALL_BUNDLE"
rm -rf "$TMP_DIR"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$INSTALL_BUNDLE"

echo "BUILD_OK: $INSTALL_BUNDLE"
