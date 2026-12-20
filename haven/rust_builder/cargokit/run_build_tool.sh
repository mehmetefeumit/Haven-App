#!/usr/bin/env bash

set -e

BASEDIR=$(dirname "$0")

mkdir -p "$CARGOKIT_TOOL_TEMP_DIR"

cd "$CARGOKIT_TOOL_TEMP_DIR"

BUILD_TOOL_PKG_DIR="$BASEDIR/build_tool"

if [[ -z $FLUTTER_ROOT ]]; then # not defined
  DART=dart
else
  DART="$FLUTTER_ROOT/bin/cache/dart-sdk/bin/dart"
fi

# The tool is resolved from its own pubspec.lock, the one the dependency audit
# judges, and nothing else (`--enforce-lockfile`; scripts/ci/dependency_audit.py
# holds this): a path dependency's lockfile is ignored, so a wrapper package
# would resolve afresh. It is resolved in a copy, so the Cargokit folder gets no
# .dart_tool, and the copy's package config is then pointed back at the
# original: the Android build finds its linker, this script, next to the
# build_tool package it runs from.
compile_tool() (
  set -e
  rm -rf build_tool .dart_tool
  cp -R "$BUILD_TOOL_PKG_DIR" build_tool
  rm -rf build_tool/.dart_tool
  (cd build_tool && "$DART" pub get --enforce-lockfile --no-precompile)
  cat << 'EOF' > repoint_config.dart
import 'dart:convert';
import 'dart:io';

void main(List<String> args) {
  final config = jsonDecode(File(args[0]).readAsStringSync()) as Map<String, dynamic>;
  final packages = config['packages'] as List<dynamic>;
  final tool = packages.singleWhere((p) => p['name'] == 'build_tool') as Map<String, dynamic>;
  tool['rootUri'] = Directory(args[2]).absolute.uri.toString();
  File(args[1])
    ..createSync(recursive: true)
    ..writeAsStringSync(jsonEncode(config));
}
EOF
  "$DART" repoint_config.dart build_tool/.dart_tool/package_config.json \
    .dart_tool/package_config.json "$BUILD_TOOL_PKG_DIR"
  mkdir -p bin
  "$DART" compile kernel --packages .dart_tool/package_config.json \
    "$BUILD_TOOL_PKG_DIR/bin/build_tool.dart" -o bin/build_tool_runner.dill
)

# Create alias for `shasum` if it does not exist and `sha1sum` exists
if ! [ -x "$(command -v shasum)" ] && [ -x "$(command -v sha1sum)" ]; then
  shopt -s expand_aliases
  alias shasum="sha1sum"
fi

# Dart run will not cache any package that has a path dependency, which
# is the case for our build_tool_runner. So instead we precompile the package
# ourselves.
# To invalidate the cached kernel we use the hash of ls -LR of the build_tool
# package directory and of this script, which decides how the tool is
# resolved. This should be good enough, as the build_tool package
# itself is not meant to have any path dependencies.

if [[ "$OSTYPE" == "darwin"* ]]; then
  PACKAGE_HASH=$(ls -lTR "$BUILD_TOOL_PKG_DIR" "$BASEDIR/run_build_tool.sh" | shasum)
else
  PACKAGE_HASH=$(ls -lR --full-time "$BUILD_TOOL_PKG_DIR" "$BASEDIR/run_build_tool.sh" | shasum)
fi

PACKAGE_HASH_FILE=".package_hash"

if [ -f "$PACKAGE_HASH_FILE" ]; then
    EXISTING_HASH=$(cat "$PACKAGE_HASH_FILE")
    if [ "$PACKAGE_HASH" != "$EXISTING_HASH" ]; then
        rm "$PACKAGE_HASH_FILE"
    fi
fi

# Run pub get if needed.
if [ ! -f "$PACKAGE_HASH_FILE" ]; then
    compile_tool
    echo "$PACKAGE_HASH" > "$PACKAGE_HASH_FILE"
fi

# Rebuild the tool if it was deleted by Android Studio
if [ ! -f "bin/build_tool_runner.dill" ]; then
  compile_tool
fi

set +e

"$DART" bin/build_tool_runner.dill "$@"

exit_code=$?

# 253 means invalid snapshot version.
if [ $exit_code == 253 ]; then
  compile_tool
  "$DART" bin/build_tool_runner.dill "$@"
  exit_code=$?
fi

exit $exit_code
