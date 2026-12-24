#!/usr/bin/env bash
exec bash "$(dirname -- "${BASH_SOURCE[0]}")/desktop/linux/package-linux.sh" "$@"
