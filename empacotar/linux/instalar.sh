#!/bin/sh
# Instala o Stream só para quem está usando o PC: o programa, a entrada no menu e o ícone.
#
#   empacotar/linux/instalar.sh <executável>
#
# No Wayland o ícone da barra de tarefas só aparece com a entrada no menu instalada: é por ela que
# o sistema liga a janela ao ícone.
set -eu

executavel="$1"
aqui="$(cd "$(dirname "$0")" && pwd)"
dados="${XDG_DATA_HOME:-$HOME/.local/share}"
programa="$HOME/.local/bin/stream"

install -Dm755 "$executavel" "$programa"
install -Dm644 "$aqui/stream.svg" "$dados/icons/hicolor/scalable/apps/stream.svg"
install -Dm644 "$aqui/stream.png" "$dados/icons/hicolor/256x256/apps/stream.png"
mkdir -p "$dados/applications"
# Com o caminho inteiro, funciona mesmo que ~/.local/bin não esteja no PATH.
awk -v programa="$programa" '/^Exec=/ { print "Exec=\"" programa "\""; next } { print }' \
  "$aqui/stream.desktop" > "$dados/applications/stream.desktop"

if command -v gtk-update-icon-cache > /dev/null; then
  gtk-update-icon-cache -qtf "$dados/icons/hicolor" || true
fi
if command -v update-desktop-database > /dev/null; then
  update-desktop-database -q "$dados/applications" || true
fi
echo "Pronto: $programa"
