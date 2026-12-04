/// Widget tests for [DiagnosticReportPage].
///
/// The page's promise is that the user sees the exact report before anything
/// happens, and that Copy puts exactly that text — and only it — on the
/// clipboard. Haven sends it nowhere.
library;

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/pages/settings/diagnostic_report_page.dart';
import 'package:haven/src/providers/diagnostic_report_provider.dart';
import 'package:haven/src/providers/live_sync_provider.dart';
import 'package:haven/src/providers/location_access_provider.dart';
import 'package:haven/src/providers/own_reachability_provider.dart';
import 'package:haven/src/providers/relay_status_provider.dart';
import 'package:haven/src/services/circle_service.dart';
import 'package:haven/src/services/clock_skew_detector.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/theme/theme.dart';

const _report = DiagnosticReport(
  platform: DiagnosticPlatform.ios,
  liveSync: true,
  connection: SyncConnectionPhase.connected,
  clock: ClockSkewSignal.none,
  locationAccess: LocationAccessStatus.available,
  locationPermission: LocationPermissionTier.always,
  backgroundSharing: true,
  backgroundDisclosure: DisclosureState.current,
  batteryOptimization: BatteryOptimization.notApplicable,
  reachability: OwnReachability.ready,
  circles: CountBucket.aFew,
  invitations: CountBucket.none,
  circleCauses: {CircleRecoveryCause.awaitingRelays: CountBucket.one},
  circlesWithoutCause: CountBucket.one,
  circlesUnread: CountBucket.none,
  lastSendAcknowledged: AgeBucket.underFiveMinutes,
  lastPeerLocation: AgeBucket.underAnHour,
  relayHolds: {},
  relayCells: {
    RelayKind.keyPackage: {KindPresence.current: CountBucket.aFew},
  },
  inboxReads: {},
);

/// The method a platform message calls, decoded with the codec its channel
/// uses (an accessibility event by its type); `?` for anything else.
String _methodOf(String channel, ByteData? message) {
  if (message == null) return '?';
  if (channel == SystemChannels.accessibility.name) {
    final event = const StandardMessageCodec().decodeMessage(message);
    return event is Map ? '${event['type']}' : '?';
  }
  for (final codec in [const JSONMethodCodec(), const StandardMethodCodec()]) {
    try {
      return codec.decodeMethodCall(message).method;
    } on Object catch (_) {}
  }
  return '?';
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final l10n = lookupAppLocalizations(const Locale('en'));

  /// Every message the app sends to the platform, on any channel, as
  /// `<channel> <method>`, and the text of each clipboard write.
  late List<String> platformCalls;
  late List<String> clipboard;

  setUp(() {
    platformCalls = [];
    clipboard = [];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      ..setMockMethodCallHandler(SystemChannels.platform, (call) async {
        if (call.method == 'Clipboard.setData') {
          clipboard.add((call.arguments as Map)['text'] as String);
        }
        return null;
      })
      ..allMessagesHandler = (channel, handler, message) {
        platformCalls.add('$channel ${_methodOf(channel, message)}');
        return handler?.call(message);
      };
  });

  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      ..allMessagesHandler = null
      ..setMockMethodCallHandler(SystemChannels.platform, null);
  });

  Widget app({
    Future<DiagnosticReport> Function()? report,
    Locale locale = const Locale('en'),
    TextScaler textScaler = TextScaler.noScaling,
    ThemeData? theme,
  }) => ProviderScope(
    overrides: [
      diagnosticReportProvider.overrideWith(
        (ref) => report == null ? Future.value(_report) : report(),
      ),
    ],
    child: MaterialApp(
      theme: theme,
      locale: locale,
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      builder: (context, child) => MediaQuery(
        data: MediaQuery.of(context).copyWith(textScaler: textScaler),
        child: child!,
      ),
      home: const DiagnosticReportPage(),
    ),
  );

  String shownText(WidgetTester tester) => tester
      .widget<SelectableText>(find.byKey(WidgetKeys.diagnosticReportText))
      .data!;

  testWidgets('shows exactly the rendered report, and what it is', (
    tester,
  ) async {
    await tester.pumpWidget(app());
    await tester.pumpAndSettle();

    expect(shownText(tester), _report.render());
    expect(find.text(l10n.diagnosticReportIntro), findsOneWidget);
    expect(find.text(l10n.diagnosticReportPrivacy), findsOneWidget);
    // Opening the page writes nothing anywhere.
    expect(clipboard, isEmpty);
  });

  testWidgets('Copy puts exactly the shown text on the clipboard, and '
      'nothing else leaves the page', (tester) async {
    await tester.pumpWidget(app());
    await tester.pumpAndSettle();
    final shown = shownText(tester);
    final opening = platformCalls.toSet();
    platformCalls.clear();

    await tester.ensureVisible(find.byKey(WidgetKeys.diagnosticReportCopy));
    await tester.tap(find.byKey(WidgetKeys.diagnosticReportCopy));
    await tester.pumpAndSettle();

    expect(clipboard, [shown]);
    expect(find.text(l10n.diagnosticReportCopied), findsOneWidget);
    // Confirmed as the public-key copies are (`npub_qr_code.dart`).
    final confirmation = tester.widget<SnackBar>(find.byType(SnackBar));
    expect(confirmation.duration, const Duration(seconds: 2));
    expect(confirmation.behavior, SnackBarBehavior.floating);
    // Every message to the platform, on every channel. Opening: the test's
    // MaterialApp and the app bar describing the window, and the selectable
    // text asking what the platform offers — queries, none carrying the
    // report. SystemChrome sends an overlay style only when it differs from
    // the last one this process sent, so whether that one appears depends on
    // the tests before.
    expect(
      opening.difference({
        'flutter/platform SystemChrome.setSystemUIOverlayStyle',
      }),
      {
        'flutter/navigation routeInformationUpdated',
        'flutter/navigation selectSingleEntryHistory',
        'flutter/platform Clipboard.hasStrings',
        'flutter/platform LiveText.isLiveTextInputAvailable',
        'flutter/platform SystemChrome.setApplicationSwitcherDescription',
        'flutter/processtext ProcessText.queryTextActions',
      },
    );
    // Copying: the tap's own feedback and the copy's haptic, which carry
    // nothing, then the one clipboard write.
    expect(platformCalls, [
      'flutter/accessibility tap',
      'flutter/platform SystemSound.play',
      'flutter/platform HapticFeedback.vibrate',
      'flutter/platform Clipboard.setData',
    ]);
  });

  testWidgets('a second Copy while the confirmation is still sliding in '
      'takes effect at once', (tester) async {
    await tester.pumpWidget(app());
    await tester.pumpAndSettle();
    final copy = find.byKey(WidgetKeys.diagnosticReportCopy);
    await tester.ensureVisible(copy);

    await tester.tap(copy);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 60));
    expect(
      tester.binding.hasScheduledFrame,
      isTrue,
      reason: 'the confirmation must still be moving',
    );
    await tester.tap(copy);
    await tester.pump();

    expect(clipboard, [_report.render(), _report.render()]);
  });

  testWidgets('while the report is being built, a labelled progress '
      'indicator shows and there is nothing to copy', (tester) async {
    final pending = Completer<DiagnosticReport>();
    await tester.pumpWidget(app(report: () => pending.future));
    await tester.pump();

    expect(
      find.bySemanticsLabel(l10n.diagnosticReportBuilding),
      findsOneWidget,
    );
    expect(find.byKey(WidgetKeys.diagnosticReportCopy), findsNothing);
    expect(find.byKey(WidgetKeys.diagnosticReportText), findsNothing);

    pending.complete(_report);
    await tester.pumpAndSettle();
    expect(shownText(tester), _report.render());
  });

  testWidgets('a report that cannot be built says so in fixed copy, never '
      'the error, and Try Again builds it anew', (tester) async {
    var attempts = 0;
    await tester.pumpWidget(
      app(
        report: () async {
          if (++attempts == 1) throw StateError('CANARY wss://relay.example');
          return _report;
        },
      ),
    );
    await tester.pumpAndSettle();

    expect(find.text(l10n.createCircleSomethingWentWrong), findsOneWidget);
    expect(find.textContaining('CANARY'), findsNothing);
    expect(find.textContaining('wss'), findsNothing);
    expect(find.byKey(WidgetKeys.diagnosticReportCopy), findsNothing);

    await tester.tap(find.text(l10n.commonTryAgain));
    await tester.pumpAndSettle();

    expect(attempts, 2);
    expect(shownText(tester), _report.render());
    expect(find.text(l10n.createCircleSomethingWentWrong), findsNothing);
  });

  testWidgets('a screen reader reads the report text itself', (tester) async {
    final handle = tester.ensureSemantics();
    await tester.pumpWidget(app());
    await tester.pumpAndSettle();

    expect(
      tester.getSemantics(find.byKey(WidgetKeys.diagnosticReportText)).value,
      _report.render(),
    );
    handle.dispose();
  });

  testWidgets('meets the tap-target, labelling and contrast guidelines in '
      'both themes', (tester) async {
    final handle = tester.ensureSemantics();
    for (final theme in [HavenTheme.light(), HavenTheme.dark()]) {
      await tester.pumpWidget(app(theme: theme));
      await tester.pumpAndSettle();
      await expectLater(tester, meetsGuideline(androidTapTargetGuideline));
      await expectLater(tester, meetsGuideline(iOSTapTargetGuideline));
      await expectLater(tester, meetsGuideline(labeledTapTargetGuideline));
      await expectLater(tester, meetsGuideline(textContrastGuideline));
    }
    handle.dispose();
  });

  testWidgets('lays out at 200% text on a narrow phone without overflow', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(320, 640);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    await tester.pumpWidget(app(textScaler: const TextScaler.linear(2)));
    await tester.pumpAndSettle();

    expect(tester.takeException(), isNull);
    final copy = find.byKey(WidgetKeys.diagnosticReportCopy);
    await tester.ensureVisible(copy);
    await tester.tap(copy);
    await tester.pump();
    expect(clipboard, [_report.render()]);
  });

  testWidgets('in a right-to-left language the English report stays left to '
      'right and the explanation follows the locale', (tester) async {
    await tester.pumpWidget(app(locale: const Locale('ar')));
    await tester.pumpAndSettle();

    expect(tester.takeException(), isNull);
    final report = find.byKey(WidgetKeys.diagnosticReportText);
    expect(Directionality.of(tester.element(report)), TextDirection.ltr);
    expect(
      Directionality.of(tester.element(find.byType(AppBar))),
      TextDirection.rtl,
    );
    expect(shownText(tester), _report.render());
  });
}
