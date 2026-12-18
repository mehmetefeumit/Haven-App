#
# To learn more about a Podspec see http://guides.cocoapods.org/syntax/podspec.html.
# Run `pod lib lint rust_lib_haven.podspec` to validate before publishing.
#
Pod::Spec.new do |s|
  s.name             = 'rust_lib_haven'
  s.version          = '0.0.1'
  s.summary          = 'A new Flutter FFI plugin project.'
  s.description      = <<-DESC
A new Flutter FFI plugin project.
                       DESC
  s.homepage         = 'http://example.com'
  s.license          = { :file => '../LICENSE' }
  s.author           = { 'Your Company' => 'email@example.com' }

  # This will ensure the source files in Classes/ are included in the native
  # builds of apps using this FFI plugin. Podspec does not support relative
  # paths, so Classes contains a forwarder C file that relatively imports
  # `../src/*` so that the C sources can be shared among all target platforms.
  s.source           = { :path => '.' }
  s.source_files = 'Classes/**/*'
  s.dependency 'Flutter'
  s.platform = :ios, '11.0'

  # Flutter.framework does not contain a i386 slice.
  s.pod_target_xcconfig = { 'DEFINES_MODULE' => 'YES', 'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'i386' }
  s.swift_version = '5.0'

  s.script_phase = {
    :name => 'Build Rust library',
    # First argument is relative path to the rust crate (containing Cargo.toml), second is name of rust library
    # -force_load below links every member of the archive. Thin LTO kept
    # rusqlite 0.40's unreached trace wrappers, which call the tracer
    # SQLITE_OMIT_TRACE compiles out (Security Rule 15), out of that link. The
    # one such call left is reached, at every close of MDK's store, so
    # haven-core defines it (haven-core/native/sqlite3_trace_v2.c) and LTO no
    # longer decides the link; it stays because no Apple link has been made
    # without it. Thin, because fat LTO of the debug build was killed at a
    # 10 GB memory cap.
    # scripts/ci/check_sqlcipher_logger_omitted.sh holds this line.
    :script => 'CARGO_PROFILE_DEV_LTO=thin CARGO_PROFILE_RELEASE_LTO=thin sh "$PODS_TARGET_SRCROOT/../cargokit/build_pod.sh" .. rust_lib_haven',
    :execution_position => :before_compile,
    :input_files => ['${BUILT_PRODUCTS_DIR}/cargokit_phony'],
    # Let XCode know that the static library referenced in -force_load below is
    # created by this build step.
    :output_files => ["${BUILT_PRODUCTS_DIR}/librust_lib_haven.a"],
  }
  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    # Flutter.framework does not contain a i386 slice.
    'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'i386',
    'OTHER_LDFLAGS' => '-force_load ${BUILT_PRODUCTS_DIR}/librust_lib_haven.a',
  }
end