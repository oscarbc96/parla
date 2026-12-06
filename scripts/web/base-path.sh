#!/bin/sh
# The path part of a public base address, always with a trailing slash:
#   https://host -> /, https://host/app -> /app/, /app -> /app/.
# Sourced by build.sh; run directly it prints the path of $1.
web_base_path() {
  case "$1" in */) base=$1 ;; *) base=$1/ ;; esac
  case "$base" in
    *://*/*) printf '/%s\n' "${base#*://*/}" ;;
    *) printf '%s\n' "$base" ;;
  esac
}
[ "${0##*/}" != base-path.sh ] || web_base_path "$1"
