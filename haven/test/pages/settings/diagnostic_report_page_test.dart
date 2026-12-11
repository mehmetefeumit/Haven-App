/// Widget tests for [DiagnosticReportPage].
///
/// The page's promise is that the user sees the exact report before anything
/// happens, and that Copy puts exactly that text — and only it — on the
/// clipboard. Haven sends it nowhere.
library;

import 'dart:async';
import 'dart:convert';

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
import 'package:haven/src/services/ios_background_session_service.dart';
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
  iosBackground: IosBackgroundLaunches(
    backgroundRefresh: IosBackgroundRefresh.available,
    lowPowerMode: false,
    lastLocationStart: AgeBucket.underADay,
    lastRefreshStart: AgeBucket.underAnHour,
    lastProcessingStart: AgeBucket.never,
  ),
  androidSystem: null,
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

/// A message the app sent to the platform, and every string it carries.
class _Sent {
  _Sent(this.channel, ByteData? message, {required this.afterCopy})
    : call = _callOf(message),
      strings = _stringsOf(message);

  final String channel;
  final MethodCall? call;
  final List<String> strings;
  final bool afterCopy;

  bool get isClipboardWrite =>
      channel == SystemChannels.platform.name &&
      call?.method == 'Clipboard.setData';

  bool carriesAny(Iterable<String> needles) =>
      strings.any((s) => needles.any(s.contains));

  @override
  String toString() => '$channel ${call?.method ?? '(not a method call)'}';
}

MethodCall? _callOf(ByteData? message) {
  if (message == null) return null;
  for (final codec in [const JSONMethodCodec(), const StandardMethodCodec()]) {
    try {
      return codec.decodeMethodCall(message);
    } on Object catch (_) {}
  }
  return null;
}

/// The message's bytes read as text, plus every string leaf under every codec
/// the framework and plugins use: whatever a decoder at the other end could
/// read out of it. Leaves, never a map's `toString`, so a `{key: value}`
/// rendering cannot pass for a report line.
List<String> _stringsOf(ByteData? message) {
  if (message == null) return const [];
  final bytes = message.buffer.asUint8List(
    message.offsetInBytes,
    message.lengthInBytes,
  );
  final strings = [utf8.decode(bytes, allowMalformed: true)];
  void leaves(Object? value) {
    switch (value) {
      case final String s:
        strings.add(s);
      case final Map<Object?, Object?> m:
        [...m.keys, ...m.values].forEach(leaves);
      case final Iterable<Object?> l:
        l.forEach(leaves);
    }
  }

  for (final decode in <Object? Function()>[
    () => const StandardMessageCodec().decodeMessage(message),
    () => const JSONMessageCodec().decodeMessage(message),
    () => const StandardMethodCodec().decodeMethodCall(message).arguments,
    () => const JSONMethodCodec().decodeMethodCall(message).arguments,
  ]) {
    try {
      leaves(decode());
    } on Object catch (_) {}
  }
  return strings;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final l10n = lookupAppLocalizations(const Locale('en'));

  /// Every message the app sends to the platform, on any channel, and the
  /// text of each clipboard write.
  late List<_Sent> sent;
  late List<String> clipboard;
  var copied = false;

  setUp(() {
    sent = [];
    clipboard = [];
    copied = false;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
      ..setMockMethodCallHandler(SystemChannels.platform, (call) async {
        if (call.method == 'Clipboard.setData') {
          clipboard.add((call.arguments as Map)['text'] as String);
        }
        return null;
      })
      ..allMessagesHandler = (channel, handler, message) {
        sent.add(_Sent(channel, message, afterCopy: copied));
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

    await tester.ensureVisible(find.byKey(WidgetKeys.diagnosticReportCopy));
    copied = true;
    await tester.tap(find.byKey(WidgetKeys.diagnosticReportCopy));
    await tester.pumpAndSettle();

    expect(clipboard, [shown]);
    expect(find.text(l10n.diagnosticReportCopied), findsOneWidget);
    // Confirmed as the public-key copies are (`npub_qr_code.dart`).
    final confirmation = tester.widget<SnackBar>(find.byType(SnackBar));
    expect(confirmation.duration, const Duration(seconds: 2));
    expect(confirmation.behavior, SnackBarBehavior.floating);

    // Which messages the framework sends around a tap is the SDK's business
    // and changes with it; what may carry the report is not. The whole text
    // and each of its lines, so a report sent in part is caught too.
    final needles = {shown, ...shown.split('\n')};
    const oneWayOut =
        'the report leaves the page only through ONE clipboard write, made '
        'by the Copy tap and holding exactly the shown text';
    final writes = sent.where((m) => m.isClipboardWrite).toList();
    expect(writes, hasLength(1), reason: oneWayOut);
    expect(writes.single.afterCopy, isTrue, reason: oneWayOut);
    expect(writes.single.call!.arguments, {'text': shown}, reason: oneWayOut);
    expect(
      sent.where((m) => !m.isClipboardWrite && m.carriesAny(needles)),
      isEmpty,
      reason:
          'these platform messages carry report text: that is a way out '
          'other than Copy, which the page promises does not exist '
          '(INV-K-DIAGNOSTIC-REPORT-CARRIES-NO-IDENTIFIER-AND-IS-NEVER-SENT)',
    );
    expect(
      sent.where((m) => !m.channel.startsWith('flutter/')).toSet(),
      isEmpty,
      reason:
          "the page reached a channel outside the framework's flutter/ "
          'namespace — a plugin (share, file, URL, network) is a new way the '
          'report could leave; the page must reach none',
    );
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
