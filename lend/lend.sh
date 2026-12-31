#!/bin/sh
# Lends the iPhone or iPad that is connected to this Mac, until you press Control-C.
set -eu
lend() {
  if [ "$(uname)" != Darwin ]; then
    echo "This command is only for a Mac."
    exit 1
  fi
  directory=$(mktemp -d)
  trap 'rm -rf "$directory"' EXIT
  trap 'exit 1' HUP INT TERM
  program | base64 -D > "$directory/lend"
  chmod +x "$directory/lend"
  echo "Enter the password of this Mac if it asks for it."
  sudo "$directory/lend" "$@" < /dev/tty
}
