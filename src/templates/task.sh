#!/bin/bash

# https://gist.github.com/mohanpedala/1e2ff5661761d3abd0385e8223e16425
set -eo pipefail

# load env vars from .env file as shell code, and values with spaces should be quoted: NAME="hello world"
# variables that are already set, such as PORT=9000 ./task.sh start, are not overwritten
# .env file with encrypted values is skipped, because it is decrypted and loaded by tk
if [ -f .env ] && ! grep -qE "^[^#]*=[\"']?encrypted:" .env; then
  exported_vars=$(export -p)
  set -a
  . ./.env
  set +a
  # readonly variables, such as SHELLOPTS, can't be set again
  eval "$exported_vars" 2>/dev/null || true
fi

function help() {
  echo "$1 <command> [options]"
  echo
  echo "commands: start, stop"
}

function start() {
  echo "starting..."
}

function stop() {
  echo "stopping..."
}

case "$1" in
start)
  start
  ;;
stop)
  stop
  ;;
run-script)
  . ./your_script "$2"
  ;;
*)
  help task
  exit 1
  ;;
esac
