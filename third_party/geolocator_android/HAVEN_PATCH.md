# geolocator_android 5.3.1, patched for Haven

Upstream: pub.dev `geolocator_android` 5.3.1 (MIT, Baseflow), archive
sha256 `913c686ad80c3d1bc6b9997298c0a6dadff69e5ce6c23a31e0543985df7fe25c`.
`haven/pubspec.yaml` selects this copy through `dependency_overrides`. Once
pub.dev publishes a newer version, `scripts/ci/check_vendored_current.sh` makes
it a dependency-audit finding: the daily audit opens an issue for it and the
release gate refuses to release until this copy is moved.

## Why

Upstream links `com.google.android.gms:play-services-location`
unconditionally, so every APK that uses geolocator ships Google Play Services
classes, and Haven's listing on Zapstore read "Google services" because of
them. Upstream offers no build without it (Baseflow/flutter-geolocator#841,
#1481). Haven already asks for every position, last-known read and stream with
`forceLocationManager: true`; the one call that still reached Play Services
was `isLocationServiceEnabled`, which upstream always routes through the
fused client when Play Services is installed.

## The patch

- `FusedLocationClient.java` is deleted.
- `GeolocationManager.createLocationClient` always returns the platform
  `LocationManagerClient`; `isGooglePlayServicesAvailable` and its imports
  are gone.
- `android/build.gradle` no longer declares `play-services-location`.
- `example/`, `test/` and `android/src/androidTest/` are not copied;
  `publish_to: none` is added.

Nothing else differs from the upstream archive. Upstream's Dart docs for
`AndroidSettings.forceLocationManager` and `maxUpdateAge` still describe the
fused client; in this copy neither changes anything, because every client is
the `LocationManagerClient`. `scripts/ci/check_no_google_services.sh` fails
if a Play Services, Firebase or ML Kit class, manifest entry or dependency
comes back.

## Upgrading

Download the new archive from `https://pub.dev/api/archives/geolocator_android-<version>.tar.gz`,
record its sha256 and version here (the heading and the line above;
`check_vendored_current.sh --static` holds the heading to the copy's
`pubspec.yaml`), unpack it over this directory, and re-apply the four edits
above. Upstream's
own changes come with it, so read the upstream changelog first.

```diff
diff -ru upstream/android/build.gradle ./android/build.gradle
--- upstream/android/build.gradle
+++ ./android/build.gradle
@@ -42,7 +42,6 @@
 }
 
 dependencies {
-    implementation 'com.google.android.gms:play-services-location:21.2.0'
     implementation 'androidx.core:core:1.18.0'
 
     testImplementation 'junit:junit:4.13.2'
deleted: android/src/main/java/com/baseflow/geolocator/location/FusedLocationClient.java
diff -ru upstream/android/src/main/java/com/baseflow/geolocator/location/GeolocationManager.java ./android/src/main/java/com/baseflow/geolocator/location/GeolocationManager.java
--- upstream/android/src/main/java/com/baseflow/geolocator/location/GeolocationManager.java
+++ ./android/src/main/java/com/baseflow/geolocator/location/GeolocationManager.java
@@ -9,8 +9,6 @@
 
 import com.baseflow.geolocator.errors.ErrorCallback;
 import com.baseflow.geolocator.errors.ErrorCodes;
-import com.google.android.gms.common.ConnectionResult;
-import com.google.android.gms.common.GoogleApiAvailability;
 
 import java.util.List;
 import java.util.concurrent.CopyOnWriteArrayList;
@@ -69,31 +67,12 @@
     locationClient.stopPositionUpdates();
   }
 
+  // Haven: always the platform LocationManager; the Play Services client is removed (HAVEN_PATCH.md).
   public LocationClient createLocationClient(
       Context context,
       boolean forceAndroidLocationManager,
       @Nullable LocationOptions locationOptions) {
-    if (forceAndroidLocationManager) {
-      return new LocationManagerClient(context, locationOptions);
-    }
-
-    return isGooglePlayServicesAvailable(context)
-        ? new FusedLocationClient(context, locationOptions)
-        : new LocationManagerClient(context, locationOptions);
-  }
-
-  private boolean isGooglePlayServicesAvailable(Context context) {
-    try {
-      GoogleApiAvailability googleApiAvailability = GoogleApiAvailability.getInstance();
-      int resultCode = googleApiAvailability.isGooglePlayServicesAvailable(context);
-      return resultCode == ConnectionResult.SUCCESS;
-    }
-    // If the Google API class is not available conclude that the play services
-    // are unavailable. This might happen when the GMS package has been excluded by
-    // the app developer due to its proprietary license.
-    catch(NoClassDefFoundError e) {
-      return false;
-    }
+    return new LocationManagerClient(context, locationOptions);
   }
 
   @Override
diff -ru upstream/pubspec.yaml ./pubspec.yaml
--- upstream/pubspec.yaml
+++ ./pubspec.yaml
@@ -3,6 +3,7 @@
 repository: https://github.com/baseflow/flutter-geolocator/tree/main/geolocator_android
 issue_tracker: https://github.com/baseflow/flutter-geolocator/issues?q=is%3Aissue+is%3Aopen
 version: 5.3.1
+publish_to: none
 
 environment:
   sdk: ^3.12.0
```
