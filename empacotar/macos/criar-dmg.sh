#!/bin/sh
# Monta o Stream.app e o instalador .dmg (sem assinatura da Apple).
#
#   empacotar/macos/criar-dmg.sh <executável> <pasta de saída>
#
# O executável pode ser universal (Apple Silicon + Intel, feito com `lipo`). O app recebe uma
# assinatura "ad hoc" (sem certificado): o macOS exige alguma assinatura para rodar em Apple
# Silicon e para lembrar a permissão de gravação de tela.
set -eu

executavel="$1"
saida="$2"
aqui="$(cd "$(dirname "$0")" && pwd)"
raiz="$(cd "$aqui/../.." && pwd)"
versao="$(sed -n 's/^version = "\(.*\)"/\1/p' "$raiz/Cargo.toml" | head -n 1)"

trabalho="$(mktemp -d)"
app="$trabalho/dmg/Stream.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$executavel" "$app/Contents/MacOS/stream"
chmod +x "$app/Contents/MacOS/stream"
sed "s/VERSAO/$versao/g" "$aqui/Info.plist" > "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"
cp "$aqui/Stream.icns" "$app/Contents/Resources/Stream.icns"
# O Stream.icon (Xcode 26 ou mais novo) traz as versões clara, escura e colorida, que o macOS 26
# escolhe conforme a aparência do Dock. Sem ele, vale o Stream.icns em qualquer aparência.
icones="$trabalho/icones"
mkdir -p "$icones"
if xcrun actool "$aqui/Stream.icon" --compile "$icones" --app-icon Stream \
  --platform macosx --target-device mac --minimum-deployment-target 13.0 \
  --output-partial-info-plist "$trabalho/icones.plist" --errors --warnings \
  && [ -f "$icones/Assets.car" ]; then
  cp "$icones/Assets.car" "$app/Contents/Resources/Assets.car"
else
  echo "Aviso: sem o ícone que muda com o tema (precisa do Xcode 26). Usando só o Stream.icns."
fi
plutil -lint "$app/Contents/Info.plist"

codesign --force --deep --sign - "$app"
codesign --verify --verbose "$app"

cp "$aqui/LEIA-ME.txt" "$trabalho/dmg/LEIA-ME.txt"
ln -s /Applications "$trabalho/dmg/Aplicativos"

mkdir -p "$saida"
dmg="$saida/Stream-$versao.dmg"
rm -f "$dmg"
hdiutil create -volname "Stream" -srcfolder "$trabalho/dmg" -ov -format UDZO "$dmg"
rm -rf "$trabalho"
echo "Pronto: $dmg"
