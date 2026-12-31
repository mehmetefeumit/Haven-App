// ignore: unused_import
import 'package:intl/intl.dart' as intl;
import 'app_localizations.dart';

// ignore_for_file: type=lint

/// The translations for English (`en`).
class AppLocalizationsEn extends AppLocalizations {
  AppLocalizationsEn([String locale = 'en']) : super(locale);

  @override
  String get appearanceTitle => 'Appearance';

  @override
  String get appearanceThemeHeader => 'Theme';

  @override
  String get appearanceThemeSystem => 'System default';

  @override
  String get appearanceThemeSystemSubtitle => 'Match your device settings';

  @override
  String get appearanceThemeLight => 'Light';

  @override
  String get appearanceThemeLightSubtitle => 'Always use the light theme';

  @override
  String get appearanceThemeDark => 'Dark';

  @override
  String get appearanceThemeDarkSubtitle => 'Always use the dark theme';

  @override
  String get appearanceLanguageTitle => 'Language';

  @override
  String get languageSystemDefault => 'System default';

  @override
  String get commonTryAgain => 'Try Again';

  @override
  String get commonDismiss => 'Dismiss';

  @override
  String get commonSettings => 'Settings';

  @override
  String get commonInvitations => 'Invitations';

  @override
  String commonPendingInvitations(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString pending invitations',
      one: '1 pending invitation',
    );
    return '$_temp0';
  }

  @override
  String get commonBack => 'Back';

  @override
  String get commonContinue => 'Continue';

  @override
  String get commonSkip => 'Skip';

  @override
  String get commonRetry => 'Retry';

  @override
  String onboardingStepOf(int current, int total) {
    final intl.NumberFormat currentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String currentString = currentNumberFormat.format(current);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Step $currentString of $totalString';
  }

  @override
  String get onboardingAppName => 'Haven';

  @override
  String get onboardingWelcomeHeadline =>
      'Private and censorship-resistant location sharing.';

  @override
  String get onboardingWelcomeCta => 'Get Started';

  @override
  String get onboardingValueProp1Title => 'Only your circles can see you';

  @override
  String get onboardingValueProp2Title => 'No one can shut it down';

  @override
  String get onboardingValueProp3Title => 'No account needed';

  @override
  String get onboardingValueProp1Summary =>
      'Encrypted on your device, so only the circles you choose can read it. Not even the relays that carry it can.';

  @override
  String get onboardingValueProp2Summary =>
      'No central server. It runs on independent relays. Many people run them, so no single company can switch it off.';

  @override
  String get onboardingValueProp3Summary =>
      'No email, phone, or sign-up. Your secret key never leaves your phone. Keep the anonymous name Haven picks, or choose your own.';

  @override
  String get onboardingCreateIdentityTitle => 'Create your identity';

  @override
  String get onboardingCreateIdentityCta => 'Create My Identity';

  @override
  String get onboardingCreateIdentityLoading => 'Setting things up…';

  @override
  String get onboardingFinishingSetup => 'Finishing setup…';

  @override
  String get onboardingFinishSetupError =>
      'Couldn\'t finish setting up your account. Check your connection and try again.';

  @override
  String get onboardingFinishSetupClockError =>
      'Couldn\'t finish setting up your account, because relays reject the time on this phone. Turn on automatic date and time in system settings, then try again.';

  @override
  String get onboardingCreateIdentityImportPrompt => 'Already have a key?';

  @override
  String get onboardingCreateIdentityImportLink => 'Import it instead';

  @override
  String get onboardingCreateIdentityError =>
      'Something went wrong creating your identity. Please try again.';

  @override
  String get onboardingImportTitle => 'Import your existing key';

  @override
  String get onboardingImportBody =>
      'Paste the secret key you backed up from another Haven-compatible app.';

  @override
  String get onboardingImportHint => 'nsec1…';

  @override
  String get onboardingImportCta => 'Import';

  @override
  String get onboardingImportLoading => 'Importing…';

  @override
  String get onboardingImportInvalid =>
      'That doesn’t look like a valid secret key. Please check and try again.';

  @override
  String get onboardingImportError =>
      'We couldn’t import that key. Please check and try again.';

  @override
  String get onboardingDisplayNameHint => 'e.g. Alex';

  @override
  String get onboardingDisplayNameError =>
      'Couldn’t save that name. Please try again.';

  @override
  String get onboardingPhotoNotSaved =>
      'Your photo couldn’t be saved. You can add it later in Settings, under Identity.';

  @override
  String get onboardingAddPhotoOptional => 'Add a photo (optional)';

  @override
  String get commonCancel => 'Cancel';

  @override
  String get commonOpenSettings => 'Open settings';

  @override
  String get settingsTitle => 'Settings';

  @override
  String get settingsIdentityTitle => 'Identity';

  @override
  String get settingsRelaysTitle => 'Relays';

  @override
  String get settingsLocationTitle => 'Location';

  @override
  String get settingsLocationSubtitleOn => 'Background sharing on';

  @override
  String get settingsLocationSubtitleOff => 'Only while Haven is open';

  @override
  String get settingsMapStyleTitle => 'Map style';

  @override
  String get settingsAboutTitle => 'About';

  @override
  String get diagnosticReportTitle => 'Diagnostic report';

  @override
  String get diagnosticReportIntro =>
      'A short summary of how sharing, invitations and relays are working on this device, to add to a bug report. The report itself is in English so the Haven team can read it.';

  @override
  String get diagnosticReportPrivacy =>
      'The report contains no names, locations, keys or relay addresses. Haven never sends it anywhere — you choose who sees it.';

  @override
  String get diagnosticReportBuilding => 'Preparing the report';

  @override
  String get diagnosticReportCopy => 'Copy report';

  @override
  String get diagnosticReportCopied => 'Report copied';

  @override
  String get settingsDebugOverlayTitle => 'Debug Log Overlay';

  @override
  String get settingsDebugOverlaySubtitle => 'Show log output on screen';

  @override
  String get relaySettingsTitle => 'Relays';

  @override
  String get relaySettingsNoIdentityTitle => 'No Identity';

  @override
  String get relaySettingsNoIdentityMessage =>
      'Create an identity first to manage relays.';

  @override
  String get relaySettingsLoadIdentityError => 'Failed to load identity.';

  @override
  String get relaySettingsInboxTitle => 'My Inbox Relays';

  @override
  String get relaySettingsKeyPackageTitle => 'My KeyPackage Relays';

  @override
  String get relaySettingsProfileTitle => 'My Profile Relays';

  @override
  String get relaySettingsProfileUnderflowTitle => 'Profile lookups paused';

  @override
  String get relaySettingsProfileUnderflowMessage =>
      'Too few Profile relays remain, so members\' names and photos will stop updating.';

  @override
  String get relaySettingsProfileUnderflowRestoreButton =>
      'Restore default profile relays';

  @override
  String get relaySettingsLoadRelaysError => 'Failed to load relays.';

  @override
  String get relaySettingsAddRelay => 'Add relay';

  @override
  String get relaySettingsRestoreDefaults => 'Restore defaults';

  @override
  String get relaySettingsAddRelayError => 'Failed to add relay.';

  @override
  String get relaySettingsRemoveRelayError => 'Failed to remove relay.';

  @override
  String get relaySettingsRestoreTitle => 'Restore default relays?';

  @override
  String relaySettingsRestoreBody(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Your current $countString relays will be replaced with Haven\'s defaults. This cannot be undone.',
      one:
          'Your current 1 relay will be replaced with Haven\'s defaults. This cannot be undone.',
    );
    return '$_temp0';
  }

  @override
  String get relaySettingsRestoreConfirm => 'Restore';

  @override
  String get relaySettingsRestoreSuccess => 'Defaults restored.';

  @override
  String get relaySettingsRestoreError => 'Failed to restore defaults.';

  @override
  String relaySettingsRemoveTooltip(String url) {
    return 'Remove $url';
  }

  @override
  String get relaySettingsStatusChecking => 'Checking';

  @override
  String relaySettingsKindLine(String kind, String status) {
    return '$kind: $status';
  }

  @override
  String get relaySettingsKindKeyPackage => 'KeyPackage';

  @override
  String get relaySettingsKindRelayList => 'Relay list';

  @override
  String get relaySettingsKindInboxList => 'Inbox list';

  @override
  String get relaySettingsPresencePublished => 'Published';

  @override
  String get relaySettingsPresenceMissing => 'Missing';

  @override
  String get relaySettingsPresenceOutdated => 'Old version';

  @override
  String get relaySettingsLookupTitle => 'Lookup relays';

  @override
  String get relaySettingsPublishingHeld =>
      'Haven won’t publish your relay settings or invitation key until you continue past the relay settings notice';

  @override
  String get relaySettingsStatusNotChecked => 'Not checked';

  @override
  String get relaySettingsPresencePublishing => 'Publishing…';

  @override
  String get relaySettingsPresenceRefused => 'Relay refused it';

  @override
  String get relaySettingsPresenceUnconfirmed => 'Relay didn\'t confirm';

  @override
  String get relaySettingsPresenceNoAnswer => 'Couldn\'t check';

  @override
  String get relaySettingsPresenceHeld => 'On hold';

  @override
  String relaySettingsInfoTooltip(String section) {
    return 'About $section';
  }

  @override
  String get relaySettingsInboxInfoWhat =>
      'When someone invites you to a circle, the invitation is delivered to these relays. Relays are independent servers that pass messages along. Haven checks them for new invitations.';

  @override
  String get relaySettingsInboxInfoKeeps =>
      'Haven keeps your inbox list here. It is a short public note that says which relays are your inbox, so people know where to send invitations. A copy also goes to the lookup relays further down this page. Invitations are sealed so that only you can open them.';

  @override
  String get relaySettingsInboxInfoMissing =>
      'People using Haven look up your inbox list on the lookup relays, and other apps may look for it on your own relays, so Haven keeps a copy on both. Each row shows whether that relay has the current version.';

  @override
  String get relaySettingsInboxInfoActions =>
      'You can add relays you trust and remove ones you no longer want. Haven won\'t let you remove the last relay on this list. Every relay on this list is public: anyone can see it in your inbox list. When you remove a relay, Haven asks it to delete your old list.';

  @override
  String get relaySettingsInboxInfoTechnical =>
      'For the technically curious: your inbox list is a Nostr event of kind 10050, and invitations arrive as gift-wrapped events of kind 1059.';

  @override
  String get relaySettingsKeyPackageInfoWhat =>
      'To add you to a circle, the person inviting you needs your invitation key, called a KeyPackage. Haven keeps it on these relays so people can invite you even while your phone is off.';

  @override
  String get relaySettingsKeyPackageInfoKeeps =>
      'Haven keeps two things here: your KeyPackage, and your relay list, a short public note that says which relays hold your KeyPackage. A copy of the relay list also goes to the lookup relays. Your KeyPackage goes only to the relays on this list. After it has been used, Haven replaces it with a fresh one, and it renews it from time to time.';

  @override
  String get relaySettingsKeyPackageInfoMissing =>
      'Each row shows whether that relay has your current KeyPackage and relay list. If a relay is missing your KeyPackage, or holds an old one Haven has replaced, people who look for it there may not be able to invite you.';

  @override
  String get relaySettingsKeyPackageInfoActions =>
      'You can add or remove relays. Haven won\'t let you remove the last relay on this list. Every relay on this list is public: anyone can see it in your relay list. When you remove a relay, Haven asks it to delete your old relay list.';

  @override
  String get relaySettingsKeyPackageInfoTechnical =>
      'For the technically curious: the KeyPackage is a Marmot event of kind 30443, and the relay list is a NIP-65 event of kind 10002.';

  @override
  String get relaySettingsProfileInfoWhat =>
      'When you save a name or photo, Haven sends your public profile to these relays. Haven also looks up other members\' names and photos here.';

  @override
  String get relaySettingsProfileInfoKeeps =>
      'Anyone can look up your profile on these relays. Your photo itself is stored on a separate photo server, and your profile holds its web address.';

  @override
  String get relaySettingsProfileInfoPrivacy =>
      'Haven sends your profile only to these relays, which it keeps apart from the relays that carry your invitations. Because your profile is public, other apps can copy it elsewhere. Haven keeps this list on your phone and never publishes it. A relay here that also carries your other Haven traffic is marked with a warning.';

  @override
  String get relaySettingsProfileInfoActions =>
      'You can add relays. Haven\'s built-in profile relays can\'t be removed, because Haven always adds them back. This section shows no symbol for each relay; your Identity page shows the profile you saved.';

  @override
  String get relaySettingsProfileInfoTechnical =>
      'For the technically curious: your profile is a Nostr event of kind 0, and the photo is stored on a Blossom server.';

  @override
  String get relaySettingsLookupInfoWhat =>
      'Lookup relays are well-known public relays where apps look for someone\'s relays when they know only that person\'s account. Haven chose them, and they are the same for everyone who uses Haven. Haven also uses them to find the people you invite.';

  @override
  String get relaySettingsLookupInfoKeeps =>
      'So that someone who knows only your account can still invite you, Haven copies your inbox list and your relay list here, unchanged. If those lists name a private relay, that name is visible here too. In this role, Haven copies only those two lists here. Some lookup relays are also Haven\'s default inbox and KeyPackage relays; while they are on your lists, they also hold what those sections describe.';

  @override
  String get relaySettingsLookupInfoMissing =>
      'Each row shows whether that relay has the current version of both lists. If a lookup relay is missing them or has old versions, people who search there may not find you. A relay can appear in more than one section; each section shows only what that role needs.';

  @override
  String get relaySettingsLookupInfoActions =>
      'This list is built into Haven, so you can\'t change it here. You control the inbox and KeyPackage lists above.';

  @override
  String get relaySettingsLookupInfoTechnical =>
      'For the technically curious: Haven copies your kind 10050 and kind 10002 events to these relays; kind 30443 goes only to your KeyPackage relays.';

  @override
  String get relaySettingsLegendTitle => 'What the symbols mean';

  @override
  String get relaySettingsLegendCurrent =>
      'Published: this relay has the current version.';

  @override
  String get relaySettingsLegendPublishing =>
      'Publishing: Haven has sent it and is waiting for the relay to confirm.';

  @override
  String get relaySettingsLegendChecking =>
      'Checking, or not checked yet: Haven is asking the relay what it has, or has not asked it yet.';

  @override
  String get relaySettingsLegendNotOnRelay =>
      'Not on this relay yet: it is missing, it is an old version, the relay refused it, or the relay didn\'t confirm. Tap a symbol to see which. Haven checks each time it starts. While it is open, it also checks about every 10 minutes for your KeyPackage and about every 30 minutes for your lists. If the relay still needs it, Haven sends it again. If a relay refused your KeyPackage or didn\'t confirm it, Haven may wait longer before sending it again. Haven can also send your KeyPackage in the background when Haven is allowed to restart sharing on its own. If one of your relays keeps showing this, you can replace it.';

  @override
  String get relaySettingsLegendKeyPackageClock =>
      'If this phone\'s clock was ahead when your KeyPackage was made, others may not be able to invite you at first, even where your KeyPackage shows as published. They may have to wait until the real time reaches the time this phone showed then.';

  @override
  String get relaySettingsLegendNoAnswer =>
      'Couldn\'t check: the relay didn\'t answer, perhaps because you\'re offline or it\'s down. Haven asks again at its next check.';

  @override
  String get relaySettingsLegendHeld =>
      'On hold: Haven isn\'t publishing this for now. A note on this page says why.';

  @override
  String get relaySettingsHeldNoRelays =>
      'Haven has nowhere to publish a list above that has no relays. Restore defaults on each empty list to publish it again.';

  @override
  String get relaySettingsHeldNotYetPublished =>
      'Haven hasn\'t published one of your relay lists yet. It does so at its next check.';

  @override
  String relaySettingsCheckSettled(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Relay check finished. $count relays aren\'t confirmed up to date.',
      one: 'Relay check finished. 1 relay isn\'t confirmed up to date.',
      zero: 'Relay check finished. Everything is up to date.',
    );
    return '$_temp0';
  }

  @override
  String relaySettingsAddedRelayUpToDate(String relay) {
    return '$relay is up to date.';
  }

  @override
  String relaySettingsAddedRelayNotUpToDate(String relay) {
    return '$relay isn\'t confirmed up to date. Its row says why.';
  }

  @override
  String get relaySettingsEmptyTitle => 'No relays configured';

  @override
  String get relaySettingsEmptyMessage =>
      'You need at least one relay so others can reach you. Tap below to restore Haven defaults.';

  @override
  String get relaySettingsProfileContaminationTooltip =>
      'Also carries other Haven traffic';

  @override
  String relaySettingsProfileContaminationSemantics(String url) {
    return 'Warning: $url also carries your other Haven traffic, so this relay could link your profile to that traffic';
  }

  @override
  String get relaySettingsInboxRefused =>
      'This relay didn\'t let Haven read your invitations. Remove it, or add another relay.';

  @override
  String get relaySettingsInboxRefusedTooltip =>
      'Didn\'t let Haven read invitations';

  @override
  String relaySettingsInboxRefusedSemantics(String url) {
    return 'Warning: $url didn\'t let Haven read your invitations';
  }

  @override
  String get relaySettingsInboxAllRefusedTitle =>
      'None of your inbox relays let Haven read your invitations';

  @override
  String get relaySettingsInboxAllRefusedMessage =>
      'Invitations sent to you won\'t reach you until one of your inbox relays lets Haven read them. Restore the defaults, or add another relay.';

  @override
  String get locationSettingsTitle => 'Location';

  @override
  String get locationSettingsDisabledSnack => 'Background sharing disabled';

  @override
  String get locationSettingsEnabledSnack => 'Background sharing enabled';

  @override
  String get locationSettingsNotificationDeniedSnack =>
      'Background sharing needs a notification so Android keeps it running. It\'s off for now. Enable notifications for Haven to turn it on.';

  @override
  String get locationSettingsBatteryOptSnack =>
      'On. Battery optimization may pause sharing on some phones. Exclude Haven from battery optimization to keep it reliable.';

  @override
  String get locationSettingsBatteryOptNote =>
      'Battery optimization is still on for Haven. Some phones use it to stop background sharing without warning. Exclude Haven to keep sharing reliable.';

  @override
  String get locationSettingsAndroidBackgroundRestrictedNote =>
      'Android is restricting Haven\'s battery use in the background, so sharing may stop and may not start again by itself. You can change this in Haven\'s app settings, under battery.';

  @override
  String get locationSettingsIosBackgroundRefreshNote =>
      'Background App Refresh is off for Haven, so iOS may not start Haven again in the background after it has been closed.';

  @override
  String get locationSettingsIosLowPowerNote =>
      'Low Power Mode is on. It pauses Background App Refresh, so iOS may not start Haven again in the background until Low Power Mode is off.';

  @override
  String get locationSettingsErrorSnack => 'Something went wrong';

  @override
  String get locationSettingsIntro =>
      'Haven shares your location with your circles whenever the app is open. Turn this on and your circles keep seeing it while Haven is in the background. Swiping Haven away does not turn this setting off; only the switch below does.';

  @override
  String get locationSettingsIntroAndroid =>
      'Sharing keeps going when you swipe Haven away. After your phone restarts normally or Haven updates, sharing starts again by itself if Haven may use your location all the time (on Android 10 or older, if Haven may use your location at all). If it may not, or if your phone switched off suddenly or crashed, sharing stays stopped and Haven shows a notification you can tap to resume. Haven shows that notification only once for each reason, not every time. If you use Android\'s Stop or Force stop on Haven, sharing stays stopped until you open it.';

  @override
  String get locationSettingsIntroAndroidNoUpdateResume =>
      'Sharing keeps going when you swipe Haven away. After your phone restarts normally, sharing starts again by itself if Haven may use your location all the time. If it may not, if Haven updates, or if your phone switched off suddenly or crashed, sharing stays stopped and Haven shows a notification you can tap to resume. Haven shows that notification only once for each reason, not every time. If you use Android\'s Stop or Force stop on Haven, sharing stays stopped until you open it.';

  @override
  String get locationSettingsIntroIos =>
      'With location set to \'Always\', sharing can start again by itself after Haven is closed, even if you have not moved; iOS decides when, so it is not guaranteed. iOS can wake Haven after you have moved a few hundred metres, and also when it refreshes apps in the background. If you swipe Haven away, sharing can still start again by itself, but iOS usually waits until you have moved a few hundred metres. After your phone restarts, this happens only once you have also unlocked it. With \'While Using the App\', sharing stops when Haven is closed and starts again when you open it.';

  @override
  String get locationSettingsToggleTitle => 'Share in background';

  @override
  String get locationSettingsToggleSubtitle =>
      'Keep sharing while Haven runs in the background';

  @override
  String get locationSettingsIosLimitedNote =>
      'Sharing keeps working in the background with your current permission, and iOS shows its blue location bar at the top of the screen while it does. If Haven is closed, sharing stops until you open it again. With \'Always\' for Haven in Settings, sharing can start again by itself after Haven is closed, even if you have not moved; iOS decides when. Under \'Always\', iOS may show its location arrow in the status bar instead of the bar.';

  @override
  String get locationSettingsResumeConsentNote =>
      'Background sharing is on. If it stops, for example when your phone restarts, Haven will not start it again by itself until you agree to the updated background-sharing notice.';

  @override
  String get locationSettingsResumeConsentAction => 'Review notice';

  @override
  String locationSettingsAndroidAllTimeNote(String optionLabel) {
    return 'Haven\'s location permission is not set to \'$optionLabel\', so sharing will not start again by itself after your phone restarts or Haven updates. It stays stopped until you open Haven. Haven reminds you with a notification only the first time.';
  }

  @override
  String get locationSettingsAndroidAllTimeAction => 'Change permission';

  @override
  String get locationBackgroundAllTimeOptionFallback => 'Allow all the time';

  @override
  String get locationSettingsAndroidHeader => 'OS settings for reliability';

  @override
  String get locationSettingsAndroidNotification =>
      'Haven needs a persistent notification so Android keeps the background service alive. If you denied the notification permission, open Settings and allow notifications for Haven.';

  @override
  String get locationSettingsAndroidBattery =>
      'For reliable background sharing, also exclude Haven from battery optimization. Go to Settings → Apps → Haven → Battery → Unrestricted.';

  @override
  String get locationSettingsAndroidVendors =>
      'On Samsung devices, remove Haven from \"Sleeping apps\" (Device care → Battery → Background usage limits). On Xiaomi, enable Autostart for Haven.';

  @override
  String get locationSettingsIosGuidance =>
      'While background sharing is on, Haven keeps a location session running so your circles keep seeing you.';

  @override
  String get locationSettingsIosIndicatorArrow =>
      'iOS shows its location arrow in the status bar while Haven uses your location, and keeps that same arrow next to Haven in Location Services for a while afterwards.';

  @override
  String get locationSettingsIosIndicatorBar =>
      'With your \'Always\' permission, iOS shows its blue location bar at the top of the screen while Haven uses your location.';

  @override
  String get locationDisclosureTitle => 'Sharing your location';

  @override
  String get locationDisclosureWhy =>
      'Haven shows your live location to the people in the circles you choose, and shows you theirs on the map. To do this, Haven needs permission to use your device’s precise location.';

  @override
  String get locationDisclosureHow =>
      'Your location is end-to-end encrypted on your device, so only the members of the circles you choose can read it, not Haven. Haven runs no servers of its own: your encrypted updates pass through independent relays run by other people, which see your network address but never where you are. Drawing the map asks Stadia Maps for the areas around you and your circle, so it learns roughly where that is, but never your name, your key, or who is in your circles. Stadia Maps says it does not sell or trade personal information, sets no cookies on your device, and keeps server logs for about two weeks — its own policy, which Haven cannot enforce.';

  @override
  String get locationDisclosureSharing =>
      'While Haven is open and you are in a circle, your location is sent automatically every couple of minutes. There is no pause. To stop sharing with a circle, leave it.';

  @override
  String get locationDisclosureBackgroundAndroid =>
      'This app uses location data to enable sharing with your circles even when the app is closed or not in use.';

  @override
  String get locationDisclosureBackgroundIos =>
      'This app uses location data to enable sharing with your circles even when Haven is in the background and you are not using it. If location is set to \'Always\', sharing can start again by itself after Haven is closed, even if you have not moved; iOS decides when, so it is not guaranteed. iOS can wake Haven after you have moved a few hundred metres, and also when it refreshes apps in the background. If you swipe Haven away, sharing can still start again by itself, but iOS usually waits until you have moved a few hundred metres. After a restart, this happens only once you have also unlocked your phone. With \'While Using the App\', sharing stops when Haven is closed and stays stopped until you open it again.';

  @override
  String get locationDisclosureManage =>
      'You can turn background sharing off at any time in Settings → Location.';

  @override
  String get locationDisclosureAgree => 'Agree';

  @override
  String get locationDisclosureNotNow => 'Not now';

  @override
  String get locationDisclosureUpdateLead =>
      'Background sharing has changed since you turned it on. Haven can now start sharing again by itself after it has stopped, for example after your phone restarts, in the cases described below. If you choose \'Not now\', background sharing keeps working as before, but after it has stopped, it stays stopped until you open Haven.';

  @override
  String locationBackgroundAllTimeStep(String optionLabel) {
    return 'Next, on the screen Android opens, set Haven\'s location permission to \'$optionLabel\' so sharing can start again by itself after your phone restarts, and on Android 14 or newer after Haven updates. If you don\'t, sharing keeps working until your phone restarts or Haven updates, and then it stays stopped until you open Haven.';
  }

  @override
  String get fgsNotificationSharing =>
      'Haven is sending and receiving location and circle updates';

  @override
  String get androidResumeNoticeTitle => 'Location sharing has stopped';

  @override
  String get androidResumeNoticeBody =>
      'Tap to open Haven and resume sharing your location with your circles.';

  @override
  String get androidResumeNoticeChannelName => 'Sharing reminders';

  @override
  String get fgsNotificationPaused =>
      'Haven is paused — open the app to resume sharing';

  @override
  String get fgsNotificationOpen => 'Haven is open';

  @override
  String get fgsChannelName => 'Location Sharing';

  @override
  String get fgsChannelDescription =>
      'Keeps Haven sharing your encrypted location in the background.';

  @override
  String get mapStyleTitle => 'Map style';

  @override
  String get mapStyleMinimalTitle => 'Minimal';

  @override
  String get mapStyleMinimalSubtitle =>
      'Calm, low-detail canvas that follows your light or dark theme';

  @override
  String get mapStyleDetailedTitle => 'Detailed';

  @override
  String get mapStyleDetailedSubtitle =>
      'Full-colour streets, labels, and places';

  @override
  String get mapStyleOutdoorsTitle => 'Outdoors';

  @override
  String get mapStyleOutdoorsSubtitle => 'Shaded terrain with trails and parks';

  @override
  String get mapStylePreviewHeader => 'Preview';

  @override
  String get mapStylePreviewCity => 'City';

  @override
  String get mapStylePreviewNature => 'Nature';

  @override
  String mapStylePreviewSemantics(String scene, String style) {
    return 'Map preview ($scene): $style';
  }

  @override
  String get aboutTitle => 'About';

  @override
  String get aboutHeroName => 'Haven';

  @override
  String get aboutHeroTagline =>
      'Private and censorship-resistant location sharing.';

  @override
  String get aboutLicensesTitle => 'Open-source licenses';

  @override
  String get aboutLicensesLegalese => '© 2026 Haven · MIT License';

  @override
  String get aboutReportMapIssue => 'Report a map issue';

  @override
  String get aboutSupportOsm => 'Support OpenStreetMap';

  @override
  String get aboutMapAttribution =>
      '© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\nMap data licensed under ODbL';

  @override
  String get aboutLinkOpenError => 'Could not open link';

  @override
  String get aboutFooterLicense => 'Licensed under the MIT License';

  @override
  String aboutFooterVersion(String version) {
    return 'Version $version';
  }

  @override
  String get relaySettingsBackendCaption =>
      'Haven has no server of its own. Your encrypted updates pass through independent servers called relays, which cannot read your location or your messages.';

  @override
  String get commonClearAll => 'Clear All';

  @override
  String commonMemberCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString members',
      one: '1 member',
    );
    return '$_temp0';
  }

  @override
  String commonNumber(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '$countString';
  }

  @override
  String get circlesTitle => 'Circles';

  @override
  String get circlesRefreshTooltip => 'Refresh circles';

  @override
  String get circlesRequiresIdentity =>
      'Circle creation requires identity setup first';

  @override
  String get circlesCreateCta => 'Create Circle';

  @override
  String get circlesYourCircles => 'Your Circles';

  @override
  String get circlesEmptyTitle => 'No Circles Yet';

  @override
  String get circlesEmptyMessage =>
      'Create a circle to start sharing your location with trusted friends and family.';

  @override
  String get circlesSheetEmptyMessage =>
      'Create a circle to start sharing your location with trusted contacts.';

  @override
  String get circlesLoadError => 'Could not load circles';

  @override
  String get circlesSelectToView => 'Select a circle to view members';

  @override
  String get circlesNoMembers => 'No members in this circle';

  @override
  String get createCircleTitle => 'Add Members';

  @override
  String createCircleSelectedCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'Selected ($countString)';
  }

  @override
  String get createCircleEmptyTitle => 'Add circle members';

  @override
  String get createCircleEmptyMessage =>
      'Search by public key or scan their QR code to add members.';

  @override
  String get createCircleNoValidMembers => 'No valid members to invite';

  @override
  String get createCircleNoIdInQr => 'No valid public key found in QR code';

  @override
  String get memberLookupNotFound =>
      'No Haven account found for this public key yet. If they just set up Haven, try again in a minute.';

  @override
  String get memberLookupIncomplete =>
      'Couldn\'t finish checking this public key. Check your connection and try again.';

  @override
  String get createCircleSomethingWentWrong => 'Something went wrong';

  @override
  String get nameCircleTitle => 'Name Your Circle';

  @override
  String nameCircleMembersToInvite(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString members will be invited',
      one: '1 member will be invited',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleNameLabel => 'Circle Name';

  @override
  String get nameCircleNameHint => 'e.g., Family, Close Friends';

  @override
  String get nameCircleNameEmptyError => 'Please enter a circle name';

  @override
  String get nameCircleNameTooLongError => 'Name must be 50 characters or less';

  @override
  String get nameCircleSharingInfo =>
      'Everyone in this circle can see each other\'s location, and each other\'s public name and photo. Your name and photo are public on the Nostr network, not private to this circle. This circle stays separate from any others you\'re in, so its members can\'t see your other circles or who\'s in them.';

  @override
  String get nameCircleCreateCta => 'Create Circle';

  @override
  String get nameCircleStageCreatingGroup => 'Creating secure group...';

  @override
  String get nameCircleStageComplete => 'Done!';

  @override
  String nameCircleProgressSemantics(String stage) {
    return 'Creation progress: $stage';
  }

  @override
  String nameCirclePercentComplete(int percent) {
    final intl.NumberFormat percentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String percentString = percentNumberFormat.format(percent);

    return '$percentString percent complete';
  }

  @override
  String nameCircleCreatedSentSoFarSnack(String name, int sent, int total) {
    final intl.NumberFormat sentNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String sentString = sentNumberFormat.format(sent);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    String _temp0 = intl.Intl.pluralLogic(
      total,
      locale: localeName,
      other:
          'Circle \"$name\" created. $sentString of $totalString invitations sent so far. Haven keeps sending the rest for up to four days, while Haven is open and in the background when it’s allowed to restart sharing on its own. If someone hasn’t joined by then, remove them and add them again.',
      one:
          'Circle \"$name\" created. $sentString of 1 invitation sent so far. Haven keeps sending it for up to four days, while Haven is open and in the background when it’s allowed to restart sharing on its own. If they haven’t joined by then, remove them and add them again.',
    );
    return '$_temp0';
  }

  @override
  String nameCircleCreatedSnack(String name, int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Circle \"$name\" created! $countString invitations sent.',
      one: 'Circle \"$name\" created! 1 invitation sent.',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleIdentityError =>
      'Identity error. Please check your identity setup.';

  @override
  String get nameCircleCreateError =>
      'Failed to create circle. Please try again.';

  @override
  String nameCircleRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'You can be in up to $limitString circles at a time. Leave a circle to make room for a new one.';
  }

  @override
  String get circleCreateRefusedNoLocationRelay =>
      'Haven can\'t create this circle: every relay it uses for circles is, or once was, on your own relay lists, so none of them can carry it.';

  @override
  String get circleCreateRefusedCircleFull =>
      'A new circle can’t start with everyone you chose. Nothing was sent, and no circle was created. Starting with fewer people may help.';

  @override
  String get circleCreateRefusedCircleFullOne =>
      'A new circle can’t start with this person. Nothing was sent, and no circle was created.';

  @override
  String addMemberTitle(String circleName) {
    return 'Add to $circleName';
  }

  @override
  String get addMemberInfo =>
      'Once they accept, they will see everyone\'s location from that point on, never anything sent before they joined. They will also see the public keys of everyone already in this circle.';

  @override
  String get addMemberAlreadyInCircle => 'Already in this circle';

  @override
  String addMemberSendInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Send invitations',
      one: 'Send invitation',
    );
    return '$_temp0';
  }

  @override
  String addMemberSendingInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Sending invitations...',
      one: 'Sending invitation...',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentToCircle(int count, String circleName) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Invitations sent to $circleName',
      one: 'Invitation sent to $circleName',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentSoFar(int sent, int total, String circleName) {
    final intl.NumberFormat sentNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String sentString = sentNumberFormat.format(sent);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    String _temp0 = intl.Intl.pluralLogic(
      total,
      locale: localeName,
      other:
          '$sentString of $totalString invitations to $circleName sent so far. Haven keeps sending the rest for up to four days, while Haven is open and in the background when it’s allowed to restart sharing on its own. If someone hasn’t joined by then, remove them and add them again.',
      one:
          '$sentString of 1 invitation to $circleName sent so far. Haven keeps sending it for up to four days, while Haven is open and in the background when it’s allowed to restart sharing on its own. If they haven’t joined by then, remove them and add them again.',
    );
    return '$_temp0';
  }

  @override
  String addMemberReinviteNeeded(String circleName) {
    return 'Haven can’t send the invitation to $circleName. Remove that person and add them again.';
  }

  @override
  String get memberCannotReceiveInvitations =>
      'Haven can’t invite everyone you chose, because it couldn’t find where to send at least one of their invitations. Ask the people you chose to check that their app can receive invitations, then try again.';

  @override
  String get addMemberCircleFull =>
      'This circle has no room for this person, so nobody was added.';

  @override
  String get addMemberCircleFullSeveral =>
      'This circle can’t take everyone you chose, so nobody was added. Fewer people may fit.';

  @override
  String get missedInvitationsShowWho => 'Show who';

  @override
  String missedInvitationsTitle(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Invitations not sent',
      one: 'Invitation not sent',
    );
    return '$_temp0';
  }

  @override
  String get addMemberError => 'Failed to add member. Please try again.';

  @override
  String get qrScannerTitle => 'Scan QR Code';

  @override
  String get qrScannerToggleFlash => 'Toggle flash';

  @override
  String get qrScannerSwitchCamera => 'Switch camera';

  @override
  String get qrScannerInstruction => 'Position the QR code within the frame';

  @override
  String get qrScannerScanning => 'Scanning...';

  @override
  String get qrScannerCameraDenied =>
      'Haven needs camera access to scan a QR code. You can allow it in Settings.';

  @override
  String get qrScannerCameraUnavailable =>
      'The camera isn\'t available right now.';

  @override
  String get circleMemberNoRecentLocation => 'No recent location';

  @override
  String get circleMemberRemoveTooltip => 'Remove from circle';

  @override
  String circleMemberRemoveDialogTitle(String name) {
    return 'Remove $name?';
  }

  @override
  String get circleMemberRemoveDialogBody =>
      'They stop being able to read anything new from this circle once the rest of it has caught up, usually within a few minutes, longer for anyone who was offline at the time. Whatever they already received stays on their phone. To undo this you would have to invite them again.';

  @override
  String get circleMemberRemoveConfirm => 'Remove';

  @override
  String circleMemberRemoveInProgress(String name) {
    return 'Removing $name…';
  }

  @override
  String circleMemberRemoveSuccess(String name) {
    return 'Removed $name from the circle';
  }

  @override
  String circleMemberRemoveError(String name) {
    return 'Couldn\'t remove $name. Nothing changed — check your connection and try again.';
  }

  @override
  String circleMemberRemoveAwaitingAnnouncement(String name) {
    return 'Still removing $name: waiting for the relays. Until it’s done, nothing is shared with this circle.';
  }

  @override
  String get circleMemberAdmin => 'Admin';

  @override
  String get circleMemberHintNoLocation => 'no location available';

  @override
  String get circleMemberHintMember => 'member';

  @override
  String get circleMemberHintTapToCenter =>
      'tap to center map on their location';

  @override
  String get pendingMemberRetryTooltip => 'Retry validation';

  @override
  String get pendingMemberRemoveTooltip => 'Remove from list';

  @override
  String get pendingMemberValidating => 'Validating';

  @override
  String get pendingMemberValid => 'Valid';

  @override
  String get pendingMemberWarning => 'Warning';

  @override
  String get pendingMemberCheckingAvailability => 'Checking availability...';

  @override
  String get pendingMemberReadyToInvite => 'Ready to invite';

  @override
  String get pendingMemberNeedsUpdate => 'Needs to update or open Haven';

  @override
  String get memberKeyPackageStale =>
      'Haven can’t invite them right now. Ask them to open Haven, then try again.';

  @override
  String get memberSearchHint => 'Enter public key...';

  @override
  String get memberSearchPasteTooltip => 'Paste from clipboard';

  @override
  String get memberSearchAddTooltip => 'Add member';

  @override
  String get memberSearchScanTooltip => 'Scan QR Code';

  @override
  String get memberSearchHelper =>
      'Ask contacts for their public key or QR code';

  @override
  String get memberSearchNoValidId => 'No valid public key found';

  @override
  String get memberSearchAlreadyAdded => 'Member already added';

  @override
  String get memberPickerSectionRoster => 'Members of your circles';

  @override
  String get memberPickerTierRoster => 'Member of your circles';

  @override
  String get memberPickerNoMatches => 'No matches in your circles';

  @override
  String get memberPickerLoading => 'Loading people from your circles';

  @override
  String get memberPickerDirectoryUnavailable =>
      'Couldn\'t load who\'s in your circles right now';

  @override
  String memberPickerMatchesAnnouncement(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'Matches: $countString';
  }

  @override
  String get memberPickerReasonSelf => 'This is your own public key';

  @override
  String get memberPickerReadPublicKey => 'Read public key aloud';

  @override
  String get memberPickerSectionRecent => 'Recently in your circles';

  @override
  String get memberPickerTierRecent => 'Recently in your circles';

  @override
  String get memberPickerNicknameNote =>
      'Your nickname for them, not their public name';

  @override
  String memberPickerCollisionCircleLabel(String circleName) {
    return 'Circle: $circleName';
  }

  @override
  String get memberPickerStrangerLookingUp => 'Looking up published profile…';

  @override
  String get memberPickerStrangerNotFound => 'No published name found';

  @override
  String memberPickerStrangerFoundAnnouncement(String name) {
    return 'Published name: $name';
  }

  @override
  String selectedMembersMore(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '+$countString more';
  }

  @override
  String get invitationCardHeading => 'Circle invitation';

  @override
  String invitationCardSemantics(String inviter) {
    return 'Invitation to join a circle, sent by $inviter';
  }

  @override
  String invitationCardInvitedBySemantics(String inviter) {
    return 'Invited by public key $inviter';
  }

  @override
  String invitationCardInvitedBy(String inviter) {
    return 'Invited by: $inviter';
  }

  @override
  String get invitationCardNicknameNote =>
      'Your nickname for them, not their public name';

  @override
  String get invitationCardJustNow => 'Just now';

  @override
  String invitationCardDaysAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}d ago';
  }

  @override
  String invitationCardHoursAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}h ago';
  }

  @override
  String invitationCardMinutesAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}m ago';
  }

  @override
  String get invitationCardDecline => 'Decline';

  @override
  String get invitationCardAccept => 'Accept';

  @override
  String get invitationAcceptedSnack => 'Invitation accepted';

  @override
  String get invitationDeclinedSnack => 'Invitation declined';

  @override
  String get invitationAcceptError =>
      'Failed to accept invitation. Please try again.';

  @override
  String invitationNeedsNewInviteError(String name) {
    return 'This invitation can no longer be used. Ask $name to invite you again. They may need to update Haven first.';
  }

  @override
  String get rejoinDialogTitle => 'Join this circle again?';

  @override
  String rejoinDialogBody(String inviterName, String circleName) {
    return '$inviterName invited you to “$circleName”, which is already on this phone. This can happen if you were removed from it and invited back. Joining again replaces this phone’s copy of the circle. Decline ends this invitation for good; Cancel keeps it for later.';
  }

  @override
  String rejoinDialogBodyUnnamed(String circleName) {
    return 'You were invited to “$circleName”, which is already on this phone. This can happen if you were removed from it and invited back. Joining again replaces this phone’s copy of the circle. Decline ends this invitation for good; Cancel keeps it for later.';
  }

  @override
  String get rejoinDialogConfirm => 'Join again';

  @override
  String invitationRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'You can be in up to $limitString circles at a time. Leave a circle, then accept this invitation.';
  }

  @override
  String get invitationOwnChangeUnresolvedError =>
      'This invitation can’t be accepted yet. A change this phone made to the circle is still waiting for a relay to confirm it. Your invitation is kept. You can accept it later.';

  @override
  String get invitationDeclineError =>
      'Failed to decline invitation. Please try again.';

  @override
  String get circleSelectorLabel => 'Circle selector';

  @override
  String get circleSelectorPlaceholder => 'Select a circle';

  @override
  String get circleSelectorNewCircle => 'New Circle';

  @override
  String get circleSelectorLoadError => 'Failed to load circles';

  @override
  String get circleSelectorStillLoading => 'Still loading…';

  @override
  String get circleSelectorExpandedAnnouncement => 'Circle list expanded';

  @override
  String get circleSelectorCollapsedAnnouncement => 'Circle list collapsed';

  @override
  String get circleDetailsButtonTooltip => 'Circle details';

  @override
  String get circleDetailsTitle => 'Circle details';

  @override
  String circleDetailsMembersWithEpoch(String members, int epoch) {
    final intl.NumberFormat epochNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String epochString = epochNumberFormat.format(epoch);

    return '$members · epoch $epochString';
  }

  @override
  String circleDetailsMetaWithExpiry(String meta, String expiry) {
    return '$meta · expiry $expiry';
  }

  @override
  String circleDetailsExpiryMinutesShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString min',
      one: '$countString min',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySecondsShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString sec',
      one: '$countString sec',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpiryMinutesLong(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'about $countString minutes',
      one: 'about $countString minute',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySecondsLong(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString seconds',
      one: '$countString second',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySemantics(String meta, String expiry) {
    return '$meta. Haven asks relays to drop, after $expiry, the location updates you send to this circle.';
  }

  @override
  String get circleDetailsRelaysHeading => 'Relays for this circle';

  @override
  String get circleDetailsNoRelays => '(none recorded)';

  @override
  String get circleDetailsRelaysNote =>
      'This circle\'s encrypted updates travel over these relays. They were set when the circle was created and cannot be changed in Haven yet; edits to your relay list do not affect them.';

  @override
  String get circleDetailsAddMember => 'Add member';

  @override
  String get circleDetailsLeaveCircle => 'Leave Circle';

  @override
  String get circleDetailsLeavingInProgress => 'Leaving circle…';

  @override
  String get leaveCircleDialogTitle => 'Leave Circle';

  @override
  String get leaveCircleDialogBody =>
      'Leave this circle? You will stop sending your location to its members and stop seeing theirs. The last position you sent stays on their phones for up to a day. You cannot undo this: you would need a new invitation to rejoin.';

  @override
  String get leaveDisbandedCircleDialogBody =>
      'This circle has ended, so nothing is shared with it any more. Leaving removes it from this phone.';

  @override
  String get leaveRemovedCircleDialogBody =>
      'You’re no longer in this circle, so nothing is shared with it. Leaving removes it from this phone.';

  @override
  String get leaveCircleDialogAdminNote =>
      'You’re an admin of this circle. Before you leave, Haven tries to make another member an admin so the circle can keep working.';

  @override
  String get leaveCircleConfirm => 'Leave';

  @override
  String get leaveCircleIdentityUnavailable => 'Identity unavailable';

  @override
  String get leaveCircleSuccess => 'Left circle successfully';

  @override
  String get leaveCircleError => 'Failed to leave circle';

  @override
  String get legacyCircleRecreateCta => 'Re-create Circle';

  @override
  String get storageResetTitle => 'Haven has been updated';

  @override
  String get storageResetKept =>
      'Your identity is unchanged, and the public profile you already published stays as it is.';

  @override
  String get storageResetLost =>
      'To move to Haven’s new encryption engine, circles made before this update were removed. Re-create them and invite their members again. Nicknames you gave people before this update, and any profile change that had not finished saving by then, were also removed.';

  @override
  String get storageResetRelays =>
      'This update reset your relay settings to Haven’s defaults. These settings won’t be published until you continue or come back from Relay settings, so you can add your own relays first.';

  @override
  String get storageResetContinue => 'Continue';

  @override
  String get storageResetOpenRelaySettings => 'Relay settings';

  @override
  String get storageResetAcknowledgeFailed =>
      'Haven couldn’t save your answer. Until it’s saved, Haven won’t publish your relay settings or invitation key, so no one can invite you yet. Try again, or Haven will ask again the next time it opens.';

  @override
  String get circlesPanelCollapsedAnnouncement => 'Circles panel collapsed';

  @override
  String get circlesPanelExpandedAnnouncement => 'Circles panel expanded';

  @override
  String get circlesPanelSlightlyOpenAnnouncement =>
      'Circles panel slightly open';

  @override
  String get circlesPanelHalfOpenAnnouncement => 'Circles panel half open';

  @override
  String get circleMemberAnnouncementSelf => 'you';

  @override
  String get circleMemberAnnouncementFallback => 'member';

  @override
  String get invitationsRefreshTooltip => 'Refresh invitations';

  @override
  String get invitationsLoadError => 'Could not load invitations';

  @override
  String invitationsNoticeRefused(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '$countString inbox relays didn\'t let Haven read your invitations, so an invitation sent only there won\'t reach you. In Relay settings, remove them or add another relay.',
      one:
          '1 inbox relay didn\'t let Haven read your invitations, so an invitation sent only there won\'t reach you. In Relay settings, remove it or add another relay.',
    );
    return '$_temp0';
  }

  @override
  String invitationsNoticeNotSaved(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '$countString invitations arrived but couldn\'t be saved on this device.',
      one: 'An invitation arrived but couldn\'t be saved on this device.',
    );
    return '$_temp0';
  }

  @override
  String get invitationsNoticeOffline =>
      'Haven couldn\'t reach your inbox relays, so new invitations can\'t show up yet.';

  @override
  String get invitationsNoticeIncomplete =>
      'Haven couldn\'t finish checking all your inbox relays, so some invitations may not show up yet.';

  @override
  String get invitationsNoticeOpenRelaySettings => 'Relay settings';

  @override
  String get invitationsEmptyTitle => 'No Invitations';

  @override
  String get invitationsEmptyMessage =>
      'When someone invites you to a circle, it will appear here.';

  @override
  String get refreshRingSemanticNoInbox =>
      'No inbox configured, opens relay settings';

  @override
  String refreshRingSemanticChecking(int checked, int total) {
    final intl.NumberFormat checkedNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String checkedString = checkedNumberFormat.format(checked);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    String _temp0 = intl.Intl.pluralLogic(
      total,
      locale: localeName,
      other: '$checkedString of $totalString relays checked',
      one: '$checkedString of 1 relay checked',
    );
    return '$_temp0';
  }

  @override
  String refreshRingSemanticInboxAll(int total) {
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    String _temp0 = intl.Intl.pluralLogic(
      total,
      locale: localeName,
      other: 'Invitations checked on all $totalString relays',
      one: 'Invitations checked on the relay',
    );
    return '$_temp0';
  }

  @override
  String get refreshRingSemanticInboxNone =>
      'Couldn\'t check invitations on any relay';

  @override
  String refreshRingSemanticInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Invitations checked on $okString of $totalString relays';
  }

  @override
  String get refreshRingAnnouncementChecking => 'Checking relays';

  @override
  String get refreshRingAnnouncementInboxAll =>
      'Invitations checked on every relay';

  @override
  String refreshRingAnnouncementInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Invitations checked on $okString of $totalString relays';
  }

  @override
  String get refreshRingAnnouncementInboxNone =>
      'Couldn\'t check invitations on any relay';

  @override
  String get refreshRingAnnouncementNoInbox => 'No inbox configured';

  @override
  String get identityTitle => 'Identity';

  @override
  String get identityLoadError =>
      'Something went wrong loading your identity. Please try again.';

  @override
  String get identityMissingTitle => 'No Identity';

  @override
  String get identityMissingMessage =>
      'Your identity is gone. Set up a new one to keep using Haven.';

  @override
  String get identitySetUpCta => 'Set Up Identity';

  @override
  String get identityUnreadableTitle => 'Identity Not Available Yet';

  @override
  String get identityUnreadableMessage =>
      'Haven can’t read your identity on this phone right now. That doesn’t mean it is gone: Haven keeps trying and shows it here as soon as it can be read.';

  @override
  String get identityPublicKeyQrTitle => 'Public Key QR';

  @override
  String get identityPublicKeyQrSubtitle => 'How others invite you to circles';

  @override
  String get identityAdvancedTitle => 'Advanced';

  @override
  String get identityAdvancedSubtitle => 'Public key, secret key, delete';

  @override
  String get profileIsPublicNoticeTitle => 'Profile is public';

  @override
  String get profileIsPublicNoticeBody =>
      'Your display name and photo are visible to anyone on the Nostr network, not just members of your circles. Share only what you\'re comfortable making public.';

  @override
  String get identityAdvancedExportError =>
      'Failed to export secret key. Please try again.';

  @override
  String get identityAdvancedDeleteTitle => 'Delete Identity?';

  @override
  String get identityAdvancedDeleteBody =>
      'This deletes your identity and all circle data from this phone. Anything already published under it stays where it is: your name and keys on the relays that have them, your photo on any image host it was uploaded to. Make sure you have backed up your secret key if you want to recover this identity later.';

  @override
  String get identityAdvancedDeleteConfirm => 'Delete';

  @override
  String get identityAdvancedDeletedSnack => 'Identity deleted';

  @override
  String get identityAdvancedDeleteError =>
      'Failed to delete identity. Please try again.';

  @override
  String get identityAdvancedDeletingProgress => 'Deleting your identity…';

  @override
  String identityAdvancedCopiedToClipboard(String label) {
    return '$label copied to clipboard';
  }

  @override
  String get identityAdvancedSecretCopiedWarning =>
      'Secret key copied. Warning: other apps may read your clipboard. Paste it somewhere safe and clear your clipboard.';

  @override
  String get identityAdvancedMissingBody => 'No identity is set up.';

  @override
  String get identityAdvancedPublicKeyLabel => 'Public Key';

  @override
  String get identityAdvancedPublicKeyHexLabel => 'Public Key (hex)';

  @override
  String get identityAdvancedCopyValue => 'Public key';

  @override
  String get identityAdvancedCopyPublicKeyTooltip => 'Copy public key';

  @override
  String get identityAdvancedCopyHexTooltip => 'Copy hex';

  @override
  String get identityAdvancedSecretKeyTitle => 'Secret Key';

  @override
  String get identityAdvancedSecretKeyWarning =>
      'Your secret key gives full access to your identity. Never share it with anyone.';

  @override
  String get identityAdvancedRevealSecretKey => 'Reveal Secret Key';

  @override
  String get identityAdvancedHideSecretKey => 'Hide Secret Key';

  @override
  String get identityAdvancedCopySecretKeyTooltip => 'Copy secret key';

  @override
  String get identityAdvancedDeleteIdentityCta => 'Delete Identity';

  @override
  String get qrCodeLoadError =>
      'Something went wrong loading your public key. Please try again.';

  @override
  String get qrCodeYourPublicKeyLabel => 'Your public key';

  @override
  String get qrCodeWhatIsThisTitle => 'What is this?';

  @override
  String get qrCodeExplainerKeys =>
      'Haven runs on Nostr, an open network with no company account or sign-up behind it. Your identity is just a pair of keys: a secret key only you hold, and this public key made from it.';

  @override
  String get qrCodeExplainerUsername =>
      'Your public key works like a username that is safe to share. People scan this code, or paste your public key, to invite you to a circle. Sharing it cannot reveal where you are. Your display name and photo are already public, so this adds nothing.';

  @override
  String get displayNameCardTitle => 'Display Name';

  @override
  String get displayNameCardLoadError =>
      'Could not load your display name. Try again later.';

  @override
  String get displayNameCardHint => 'Enter your display name';

  @override
  String get displayNameCardSavedLabel => 'Display name saved';

  @override
  String get displayNameCardSaveLabel => 'Save display name';

  @override
  String get displayNameCardSavingLabel => 'Saving display name';

  @override
  String get displayNameCardRetryLabel => 'Save failed. Retry';

  @override
  String get displayNameCardSavedAnnouncement => 'Display name saved';

  @override
  String get displayNameCardSaveFailedAnnouncement => 'Save failed, try again';

  @override
  String get npubQrCopiedSnack => 'Public key copied to clipboard';

  @override
  String get npubQrCopyButton => 'Copy public key';

  @override
  String get circleMemberPublicKeyCopied => 'Public key copied to clipboard';

  @override
  String get circleMemberCopyPublicKeyHint => 'Copy public key';

  @override
  String get circleMemberSetNicknameMenuItem => 'Set Nickname';

  @override
  String get circleMemberCopyPublicKeyMenuItem => 'Copy Public Key';

  @override
  String get memberProfileRefreshErrorGeneric =>
      'Could not refresh profiles. Please try again.';

  @override
  String get memberDetailSheetTitle => 'Member Details';

  @override
  String get memberNicknameSheetHint => 'Enter a nickname';

  @override
  String get memberNicknameSheetLabel => 'Nickname';

  @override
  String get memberNicknameSheetSave => 'Save nickname';

  @override
  String get memberNicknameSheetClear => 'Clear nickname';

  @override
  String get memberNicknameSheetSavedAnnouncement => 'Nickname saved';

  @override
  String get memberNicknameSheetClearedAnnouncement => 'Nickname cleared';

  @override
  String get memberNicknameSheetSavedLabel => 'Nickname saved';

  @override
  String get memberNicknameSheetNoneLabel => 'No nickname set';

  @override
  String get memberNicknameSheetSavingLabel => 'Saving nickname';

  @override
  String get memberNicknameSheetRetryLabel => 'Nickname not saved. Retry';

  @override
  String get memberNicknameSheetSaveFailedAnnouncement =>
      'Nickname not saved, try again';

  @override
  String get npubQrScanLabel => 'Scan to add me';

  @override
  String get npubQrSemanticsLabel => 'QR code for your public key';

  @override
  String get photoHeaderRemoveTitle => 'Remove profile photo?';

  @override
  String get photoHeaderRemoveBody =>
      'This takes your photo off your public profile. The image file stays on any server it was uploaded to, and copies others already downloaded stay with them.';

  @override
  String get photoHeaderEditPhoto => 'Edit Photo';

  @override
  String get photoHeaderRemove => 'Remove';

  @override
  String get photoHeaderViewPhotoSemantics => 'View profile photo';

  @override
  String get photoHeaderAddPhotoSemantics => 'Add profile photo';

  @override
  String get photoHeaderChangePhotoSemantics => 'Change profile photo';

  @override
  String get avatarPickerPhotoUpdatedAnnouncement => 'Photo updated.';

  @override
  String get avatarPickerPhotoRemoved => 'Photo removed.';

  @override
  String get avatarPickerRemoveError =>
      'Could not remove your photo. Please try again.';

  @override
  String get avatarPickerUpdateError =>
      'Could not update your photo. Please try again.';

  @override
  String get avatarPickerCropTitle => 'Crop photo';

  @override
  String get avatarPickerCropDone => 'Done';

  @override
  String get avatarPickerCropCancel => 'Cancel';

  @override
  String get avatarFullscreenClose => 'Close';

  @override
  String get avatarFullscreenSemantics => 'Profile photo, full screen';

  @override
  String get avatarFullscreenLoadError => 'Couldn\'t load photo';

  @override
  String get mapLocationOffMessage =>
      'Turn on location to see yourself and your circles on the map.';

  @override
  String get mapGettingLocation => 'Getting location...';

  @override
  String get mapLocationOffTitle => 'Location is off';

  @override
  String get mapLocationErrorTitle => 'Location Error';

  @override
  String get mapLocationUnavailable => 'Location temporarily unavailable';

  @override
  String get mapLocationNoPermissionTitle => 'Haven can\'t use your location';

  @override
  String get mapLocationSharingStoppedServiceOff =>
      'Location is off on this device, so Haven has stopped sharing your location with your circles. Turn location on to start again.';

  @override
  String get mapLocationSharingStoppedPermission =>
      'Haven no longer has permission to use your location, so sharing has stopped. Allow location access to start again.';

  @override
  String get mapLocationSharingStoppedPermissionSettings =>
      'Location access for Haven is turned off in system settings, so sharing has stopped. Allow it there to start again.';

  @override
  String get mapLocationSharingStoppedBoth =>
      'Haven has stopped sharing your location. Turn location on for this device and allow Haven to use it.';

  @override
  String get mapLocationSharingStoppedUnknown =>
      'Haven has stopped receiving your location, so sharing has stopped. Check that location is on and that Haven is allowed to use it.';

  @override
  String get mapLocationAccessRestoredAnnouncement =>
      'Haven can use your location again. Sharing has resumed.';

  @override
  String get clockSkewTitle => 'This phone\'s clock is wrong';

  @override
  String get clockSkewBodyRejected =>
      'Relays reject the time this phone stamps on what Haven sends, so your location may not reach your circles and others may not be able to invite you. Turn on automatic date and time in system settings to fix it.';

  @override
  String get clockSkewBodyBehind =>
      'This phone is running behind the rest of your circles, so the locations it sends expire early, and your circles can miss some or all of them. Turn on automatic date and time in system settings to fix it.';

  @override
  String get clockSkewResolvedAnnouncement => 'The clock problem is gone.';

  @override
  String get clockSkewTitleDisagreement =>
      'A clock in one of your circles is wrong';

  @override
  String get clockSkewBodyDisagreement =>
      'This phone\'s clock and another member\'s disagree by two minutes or more. If this phone\'s is the wrong one, the locations it sends can expire before anyone sees them. Turn on automatic date and time in system settings to make sure this phone is not the one that is wrong.';

  @override
  String get clockSkewDisagreementResolvedAnnouncement =>
      'The clock warning is gone.';

  @override
  String get sharingHealthTitleStopped => 'Location sharing has stopped';

  @override
  String get sharingHealthTitleNotSending =>
      'Your location is not being shared';

  @override
  String get sharingHealthTitleNotReceiving =>
      'You are not receiving locations';

  @override
  String sharingHealthNoUpdatesMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'No updates for about $countString minutes',
      one: 'No updates for about 1 minute',
    );
    return '$_temp0';
  }

  @override
  String sharingHealthNoUpdatesHours(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'No updates for about $countString hours',
      one: 'No updates for about 1 hour',
    );
    return '$_temp0';
  }

  @override
  String sharingHealthNoUpdatesDays(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'No updates for about $countString days',
      one: 'No updates for about 1 day',
    );
    return '$_temp0';
  }

  @override
  String get sharingHealthRepairAction => 'Repair';

  @override
  String get sharingHealthRepairScheduled =>
      'Haven will repair this circle once no other changes to it are arriving. The others will catch up when their phones have picked up the repair.';

  @override
  String get sharingHealthRepairNothingToDo =>
      'Nothing to repair right now. Haven will keep trying.';

  @override
  String get sharingHealthRepairUnresolvedAnnouncement =>
      'Location sharing is still not working.';

  @override
  String get sharingHealthResumedAnnouncement =>
      'Location sharing is working again.';

  @override
  String get sharingHealthTitleQuarantined =>
      'Haven can’t open this circle right now';

  @override
  String get sharingHealthBodyQuarantined =>
      'Something went wrong loading this circle on this phone. The circle is still here.';

  @override
  String get sharingHealthTitleDisbanded => 'This circle has ended';

  @override
  String get sharingHealthBodyDisbanded =>
      'An admin ended this circle, so nothing is shared with it any more. Leave it to remove it from this phone.';

  @override
  String get sharingHealthTitleRemoved => 'You’re no longer in this circle';

  @override
  String get sharingHealthBodyRemoved =>
      'Nothing is shared with this circle any more. If you’re invited again, accepting the invitation brings it back. Leave it to remove it from this phone.';

  @override
  String get sharingHealthQuarantineRetryHint =>
      'Tries to load this circle again';

  @override
  String get sharingHealthQuarantineRetryFailedAnnouncement =>
      'Haven still can’t open this circle.';

  @override
  String get sharingHealthTitleUnrecoverable =>
      'This circle stopped working on this phone';

  @override
  String get sharingHealthBodyUnrecoverable =>
      'Haven can no longer send or receive updates in this circle on this phone. Ask one of its admins to remove you and add you back. If no one can, make a new circle with the same people.';

  @override
  String get sharingHealthTitleStalled =>
      'Haven can’t read this circle’s updates';

  @override
  String get sharingHealthBodyStalled =>
      'This phone seems to have missed a change to the circle and couldn’t find it on the relays. Ask one of its admins to remove you and add you back. If no one can, make a new circle with the same people.';

  @override
  String get sharingHealthTitlePaused => 'Haven paused this circle';

  @override
  String get sharingHealthBodyCollision =>
      'Haven found a problem with this circle on this phone and stopped sharing with it to keep your location private. Leaving the circle is the only way to fix this. To join it again, you’ll need a new invitation.';

  @override
  String get sharingHealthBodyCannotCheck =>
      'Haven couldn’t check this circle on this phone, so it paused sharing with it to keep your location private. It checks again on its own.';

  @override
  String get sharingHealthTitleLeaving => 'You’re leaving this circle';

  @override
  String get sharingHealthBodyLeaving =>
      'Nothing is shared with this circle while Haven finishes leaving it. This can take about a day. The circle disappears from this phone when it’s done.';

  @override
  String get sharingHealthBodyRemovalUnmade =>
      'A removal you asked for wasn’t made, so Haven has paused sharing your location with this circle to keep it from anyone you tried to remove.';

  @override
  String get sharingHealthBodyRemovalUnmadeNoNotice =>
      'A removal you asked for wasn’t made, so Haven has paused sharing your location with this circle to keep it from anyone you tried to remove. Open the member list to see who is still in the circle.';

  @override
  String get sharingHealthBodyDepartureDue =>
      'Someone left this circle and their departure hasn’t been completed. Until it is, Haven doesn’t share your location with this circle.';

  @override
  String get sharingHealthTitleBackgroundPaused =>
      'Background sharing is paused for this circle';

  @override
  String get sharingHealthBodyAwaitsForeground =>
      'Its relays changed while Haven was in the background. Haven finishes switching while it’s open, or in the background when it’s allowed to restart sharing on its own. Until then this circle isn’t shared in the background.';

  @override
  String get sharingHealthBodyAwaitingRelays =>
      'A change to this circle is waiting for a relay to confirm it. Until then, Haven isn’t sending your location to this circle or showing new locations from it. It keeps trying while Haven is open, and in the background when Haven is allowed to restart sharing on its own.';

  @override
  String get sharingHealthTitleRelaysRequireAuth =>
      'This circle’s relays won’t take Haven’s messages';

  @override
  String get sharingHealthBodyRelaysRequireAuth =>
      'This circle’s relays accept messages only from apps that sign in to them. Haven doesn’t sign in to send circle messages, because that would show the relays who sends them. So your location and changes can’t reach this circle. To keep sharing with these people, make a new circle.';

  @override
  String get sharingHealthBodyAcknowledged =>
      'A relay accepted a change to this circle and Haven is finishing it. Until then, this circle’s updates wait.';

  @override
  String get sharingHealthBodyStagedWithoutRecord =>
      'A change to this circle couldn’t be saved, so it wasn’t sent. Haven sorts it out, at the latest the next time it starts; until then this circle’s updates wait.';

  @override
  String get sharingHealthBodyStoredInput =>
      'This phone has updates for this circle that it hasn’t been able to process. Until it has, Haven doesn’t share your location with this circle.';

  @override
  String get sharingHealthBodySessionHeld =>
      'Haven is still closing its last connection, so location sharing is paused. It resumes once that finishes. Restarting your phone always clears it.';

  @override
  String get sharingHealthRepairHintAnyMember =>
      'Reconnects to the relays, retries sending your location, and may give this circle new encryption keys';

  @override
  String get sharingHealthAttentionAnnouncement =>
      'Location sharing needs attention in this circle. Open Circle details to see why.';

  @override
  String changeNoticeArrivedAnnouncement(String circleName) {
    return 'Something about recent changes to $circleName needs your attention. Open that circle’s details to read it.';
  }

  @override
  String get circleDetailsAttentionTooltip => 'Circle details, needs attention';

  @override
  String circleRowAttentionSemantics(String circleName) {
    return '$circleName, needs attention';
  }

  @override
  String get changeNoticeHeading => 'Changes to this circle';

  @override
  String get changeNoteRemovalUndone =>
      'A change to this circle didn’t go through. If it removed someone, they’re still in the circle and can see what’s shared with it.';

  @override
  String get changeNoteChangeUndone =>
      'A change to this circle didn’t go through, so nothing changed. If it was yours, make it again if you still want it.';

  @override
  String get changeNoteMayBeOutOfStep =>
      'A change to this circle may have reached the others without this phone knowing, so this phone may be out of step with them.';

  @override
  String get changeNoteReinviteOwed =>
      'Someone you invited is listed in this circle but can’t join, because Haven can’t send their invitation. Remove them and add them again.';

  @override
  String get changeNoteChangeUnrecorded =>
      'A change to this circle couldn’t be saved, so it wasn’t sent.';

  @override
  String get changeNoteQueuedChangeDropped =>
      'A change waiting to be made in this circle was cancelled because it could no longer be made as asked. It may already have been made another way.';

  @override
  String get changeNoteQueuedChangesHeld =>
      'Some changes to this circle are still waiting to be made.';

  @override
  String get changeNoteQueuedRemovalDropped =>
      'A removal you asked for in this circle wasn’t made. Anyone you tried to remove may still be in the circle.';

  @override
  String get changeNoteChangeWithdrawn =>
      'Another member’s change to this circle replaced one of yours, so yours wasn’t made. Make it again if you still want it.';

  @override
  String get changeNoteWelcomeOwed =>
      'Haven couldn’t confirm that an invitation to this circle was sent. If the person hasn’t joined, remove them and add them again to send a new one. If that doesn’t help, they may need to change the relays they receive invitations on.';

  @override
  String get changeNoteWelcomeTooLarge =>
      'An invitation to this circle couldn’t be sent, because it is too large for every relay the invited person receives invitations on. Adding them again won’t help on its own. First, they need to receive invitations on a relay that accepts larger messages. Then you can remove them and add them again.';

  @override
  String get changeNoteCircleFull =>
      'An invitation waiting to be sent from this circle was cancelled because the circle can’t take everyone it would add. Nobody was added.';

  @override
  String get changeNoteUnreadLocation =>
      'Some recent updates sent to this circle couldn’t be opened on this phone.';

  @override
  String get changeNoticeStillInCircleLabel => 'Still in the circle:';

  @override
  String get changeNoticeRemoveAgain => 'Remove again';

  @override
  String get changeNoticeReviewMembers => 'Review members';

  @override
  String get changeNoticeKeepMembers => 'Keep them in the circle';

  @override
  String get changeNoticeKeepConfirmTitle => 'Keep them in the circle?';

  @override
  String get changeNoticeKeepConfirmBody =>
      'Haven will no longer pause sharing with this circle because of this removal. Anyone you tried to remove who is still in the circle stays in it and can see your location whenever Haven shares it with this circle.';

  @override
  String get changeNoticeKeepConfirmAction => 'Keep them';

  @override
  String circleMemberLastSeenMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Last seen $countString minutes ago',
      one: 'Last seen 1 minute ago',
    );
    return '$_temp0';
  }

  @override
  String get mapThisLocation => 'this location';

  @override
  String get mapMemberFallbackName => 'member';

  @override
  String mapOpenInAppleMapsTitle(String label) {
    return 'Open $label in Apple Maps?';
  }

  @override
  String get mapOpenInAppleMapsBody =>
      'Only the map coordinate is sent to Apple Maps, never a name or identity.';

  @override
  String get mapOpenInAppleMapsConfirm => 'Open in Apple Maps';

  @override
  String get mapOpenMapsError => 'Could not open Maps';

  @override
  String get mapControlsZoomIn => 'Zoom in';

  @override
  String get mapControlsZoomOut => 'Zoom out';

  @override
  String get mapControlsRecenter => 'Recenter';

  @override
  String get mapControlsRecenterFab => 'Recenter on my location';

  @override
  String get mapAttributionCreditsButton => 'Map credits and licence';

  @override
  String get userLocationMarkerSemantics => 'Your location marker';

  @override
  String userLocationMarkerApproximateSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Your approximate location, from $countString minutes ago',
      one: 'Your approximate location, from 1 minute ago',
      zero: 'Your approximate location, from less than a minute ago',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerMinutesShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}m';
  }

  @override
  String memberMarkerMinutesAgoSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString minutes ago',
      one: '1 minute ago',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerNamedSemantics(String name) {
    return '$name member marker';
  }

  @override
  String get memberMarkerGenericSemantics => 'Member marker';

  @override
  String memberMarkerLastSeenSemantics(String base, String age) {
    return '$base, last seen $age';
  }

  @override
  String memberMarkerOffScreenSemantics(String name, String direction) {
    return '$name is off-screen to the $direction, tap to view';
  }

  @override
  String memberMarkerOffScreenGenericSemantics(String direction) {
    return 'A member is off-screen to the $direction, tap to view';
  }

  @override
  String get compassNorth => 'north';

  @override
  String get compassNorthEast => 'north-east';

  @override
  String get compassEast => 'east';

  @override
  String get compassSouthEast => 'south-east';

  @override
  String get compassSouth => 'south';

  @override
  String get compassSouthWest => 'south-west';

  @override
  String get compassWest => 'west';

  @override
  String get compassNorthWest => 'north-west';

  @override
  String get commonAdd => 'Add';

  @override
  String get addRelaySheetTitleInbox => 'Add Inbox relay';

  @override
  String get addRelaySheetTitleKeyPackage => 'Add KeyPackage relay';

  @override
  String get addRelaySheetTitleProfile => 'Add Profile relay';

  @override
  String get addRelaySheetHint => 'wss://relay.example.com';

  @override
  String get addRelaySheetPasteTooltip => 'Paste from clipboard';

  @override
  String get addRelaySheetErrorEmpty => 'Enter a relay address.';

  @override
  String get addRelaySheetErrorInsecureScheme =>
      'Use wss:// so traffic to this relay is encrypted.';

  @override
  String get addRelaySheetErrorHasCredentials =>
      'Relay URL must not contain credentials.';

  @override
  String get addRelaySheetErrorInvalidFormat =>
      'Enter a relay address like wss://relay.example.com.';

  @override
  String get avatarSemanticsLabel => 'User avatar';

  @override
  String avatarSemanticsFor(String initials) {
    return 'for $initials';
  }

  @override
  String get avatarSemanticsOnline => 'online';

  @override
  String get avatarSemanticsOffline => 'offline';
}
