import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_localizations/flutter_localizations.dart';
import 'package:intl/intl.dart' as intl;

import 'app_localizations_ar.dart';
import 'app_localizations_de.dart';
import 'app_localizations_en.dart';
import 'app_localizations_es.dart';
import 'app_localizations_fa.dart';
import 'app_localizations_fr.dart';
import 'app_localizations_hi.dart';
import 'app_localizations_ja.dart';
import 'app_localizations_ne.dart';
import 'app_localizations_pt.dart';
import 'app_localizations_ru.dart';
import 'app_localizations_tr.dart';
import 'app_localizations_ur.dart';

// ignore_for_file: type=lint

/// Callers can lookup localized strings with an instance of AppLocalizations
/// returned by `AppLocalizations.of(context)`.
///
/// Applications need to include `AppLocalizations.delegate()` in their app's
/// `localizationDelegates` list, and the locales they support in the app's
/// `supportedLocales` list. For example:
///
/// ```dart
/// import 'l10n/app_localizations.dart';
///
/// return MaterialApp(
///   localizationsDelegates: AppLocalizations.localizationsDelegates,
///   supportedLocales: AppLocalizations.supportedLocales,
///   home: MyApplicationHome(),
/// );
/// ```
///
/// ## Update pubspec.yaml
///
/// Please make sure to update your pubspec.yaml to include the following
/// packages:
///
/// ```yaml
/// dependencies:
///   # Internationalization support.
///   flutter_localizations:
///     sdk: flutter
///   intl: any # Use the pinned version from flutter_localizations
///
///   # Rest of dependencies
/// ```
///
/// ## iOS Applications
///
/// iOS applications define key application metadata, including supported
/// locales, in an Info.plist file that is built into the application bundle.
/// To configure the locales supported by your app, you’ll need to edit this
/// file.
///
/// First, open your project’s ios/Runner.xcworkspace Xcode workspace file.
/// Then, in the Project Navigator, open the Info.plist file under the Runner
/// project’s Runner folder.
///
/// Next, select the Information Property List item, select Add Item from the
/// Editor menu, then select Localizations from the pop-up menu.
///
/// Select and expand the newly-created Localizations item then, for each
/// locale your application supports, add a new item and select the locale
/// you wish to add from the pop-up menu in the Value field. This list should
/// be consistent with the languages listed in the AppLocalizations.supportedLocales
/// property.
abstract class AppLocalizations {
  AppLocalizations(String locale)
    : localeName = intl.Intl.canonicalizedLocale(locale.toString());

  final String localeName;

  static AppLocalizations of(BuildContext context) {
    return Localizations.of<AppLocalizations>(context, AppLocalizations)!;
  }

  static const LocalizationsDelegate<AppLocalizations> delegate =
      _AppLocalizationsDelegate();

  /// A list of this localizations delegate along with the default localizations
  /// delegates.
  ///
  /// Returns a list of localizations delegates containing this delegate along with
  /// GlobalMaterialLocalizations.delegates.
  ///
  /// Additional delegates can be added by appending to this list in
  /// MaterialApp. This list does not have to be used at all if a custom list
  /// of delegates is preferred or required.
  static const List<LocalizationsDelegate<dynamic>> localizationsDelegates =
      <LocalizationsDelegate<dynamic>>[
        delegate,
        ...GlobalMaterialLocalizations.delegates,
      ];

  /// A list of this localizations delegate's supported locales.
  static const List<Locale> supportedLocales = <Locale>[
    Locale('ar'),
    Locale('de'),
    Locale('en'),
    Locale('es'),
    Locale('fa'),
    Locale('fr'),
    Locale('hi'),
    Locale('ja'),
    Locale('ne'),
    Locale('pt'),
    Locale('ru'),
    Locale('tr'),
    Locale('ur'),
  ];

  /// Title of the Appearance settings page, which hosts the theme and language selectors. Previously labelled 'Theme'.
  ///
  /// In en, this message translates to:
  /// **'Appearance'**
  String get appearanceTitle;

  /// Section header above the light/dark/system theme options on the Appearance page.
  ///
  /// In en, this message translates to:
  /// **'Theme'**
  String get appearanceThemeHeader;

  /// Theme option: follow the device's light/dark setting.
  ///
  /// In en, this message translates to:
  /// **'System default'**
  String get appearanceThemeSystem;

  /// Subtitle under the 'System default' theme option.
  ///
  /// In en, this message translates to:
  /// **'Match your device settings'**
  String get appearanceThemeSystemSubtitle;

  /// Theme option: always use the light theme.
  ///
  /// In en, this message translates to:
  /// **'Light'**
  String get appearanceThemeLight;

  /// Subtitle under the 'Light' theme option.
  ///
  /// In en, this message translates to:
  /// **'Always use the light theme'**
  String get appearanceThemeLightSubtitle;

  /// Theme option: always use the dark theme.
  ///
  /// In en, this message translates to:
  /// **'Dark'**
  String get appearanceThemeDark;

  /// Subtitle under the 'Dark' theme option.
  ///
  /// In en, this message translates to:
  /// **'Always use the dark theme'**
  String get appearanceThemeDarkSubtitle;

  /// Label for the language selector row on the Appearance page, and the title of the language picker page it opens.
  ///
  /// In en, this message translates to:
  /// **'Language'**
  String get appearanceLanguageTitle;

  /// Language option that follows the device's system language. Selecting it removes any explicit in-app language override.
  ///
  /// In en, this message translates to:
  /// **'System default'**
  String get languageSystemDefault;

  /// Button that retries a failed operation (error states).
  ///
  /// In en, this message translates to:
  /// **'Try Again'**
  String get commonTryAgain;

  /// Tooltip on the button that closes an inline error card.
  ///
  /// In en, this message translates to:
  /// **'Dismiss'**
  String get commonDismiss;

  /// Tooltip on the floating button that opens the settings page.
  ///
  /// In en, this message translates to:
  /// **'Settings'**
  String get commonSettings;

  /// Tooltip on the invitations button when there are no pending invitations.
  ///
  /// In en, this message translates to:
  /// **'Invitations'**
  String get commonInvitations;

  /// Tooltip on the invitations button showing how many invitations are pending.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{1 pending invitation} other{{count} pending invitations}}'**
  String commonPendingInvitations(int count);

  /// Generic label/tooltip for a back navigation button.
  ///
  /// In en, this message translates to:
  /// **'Back'**
  String get commonBack;

  /// Generic primary call-to-action that advances to the next step.
  ///
  /// In en, this message translates to:
  /// **'Continue'**
  String get commonContinue;

  /// Generic secondary action that skips the current optional step.
  ///
  /// In en, this message translates to:
  /// **'Skip'**
  String get commonSkip;

  /// Generic action that retries a failed or incomplete operation (e.g. an inline pill action).
  ///
  /// In en, this message translates to:
  /// **'Retry'**
  String get commonRetry;

  /// Accessible step indicator announced on each onboarding screen transition, e.g. 'Step 2 of 5'.
  ///
  /// In en, this message translates to:
  /// **'Step {current} of {total}'**
  String onboardingStepOf(int current, int total);

  /// The app name 'Haven' as it appears in the onboarding welcome hero. A brand name, intentionally English (not translated).
  ///
  /// In en, this message translates to:
  /// **'Haven'**
  String get onboardingAppName;

  /// Welcome hero subtitle beneath the app name. 'Censorship-resistant' means no single party can block or switch off the sharing (the value prop below it explains this in plain words); translate it with the term a non-technical reader of the language recognises, not a literal calque. Identical in English to aboutHeroTagline, so keep the two identical in every locale too.
  ///
  /// In en, this message translates to:
  /// **'Private and censorship-resistant location sharing.'**
  String get onboardingWelcomeHeadline;

  /// Primary call-to-action button on the onboarding welcome screen.
  ///
  /// In en, this message translates to:
  /// **'Get Started'**
  String get onboardingWelcomeCta;

  /// Headline of the first onboarding value-prop card.
  ///
  /// In en, this message translates to:
  /// **'Only your circles can see you'**
  String get onboardingValueProp1Title;

  /// Headline of the second onboarding value-prop card.
  ///
  /// In en, this message translates to:
  /// **'No one can shut it down'**
  String get onboardingValueProp2Title;

  /// Headline of the third onboarding value-prop card.
  ///
  /// In en, this message translates to:
  /// **'No account needed'**
  String get onboardingValueProp3Title;

  /// Two-sentence explanation of the first value prop, shown under its title on the onboarding intro screen, written for a reader with no technical background. Keep it short so the intro screen fits without scrolling. The second sentence claims only that relays cannot read the location updates; never widen it to 'cannot see where you are' or 'see nothing': every relay sees the device's network address, which itself reveals a rough location.
  ///
  /// In en, this message translates to:
  /// **'Encrypted on your device, so only the circles you choose can read it. Not even the relays that carry it can.'**
  String get onboardingValueProp1Summary;

  /// Three short sentences explaining the second value prop, shown under its title on the onboarding intro screen, written for a reader with no technical background. Keep it short so the intro screen fits without scrolling. An earlier version said the app 'runs on a relay network you choose', which is false: Haven picks a new circle's relays itself, and it also contacts profile and discovery relays the user never chose. Do not reintroduce a claim that the user chooses the relays; 'independent' (run by other people, not by Haven) is the claim that holds.
  ///
  /// In en, this message translates to:
  /// **'No central server. It runs on independent relays. Many people run them, so no single company can switch it off.'**
  String get onboardingValueProp2Summary;

  /// Three short sentences explaining the third value prop, shown under its title on the onboarding intro screen, written for a reader with no technical background. Keep it short so the intro screen fits without scrolling. An earlier version claimed 'nothing links it to you', which over-claimed (the user's network address is visible to every relay, and the same key carries a renameable public profile). Keep the claim narrowed to key custody and to the name being the user's choice; the third sentence refers to the random anonymous name onboarding pre-fills, and must not promise anonymity.
  ///
  /// In en, this message translates to:
  /// **'No email, phone, or sign-up. Your secret key never leaves your phone. Keep the anonymous name Haven picks, or choose your own.'**
  String get onboardingValueProp3Summary;

  /// Title of the onboarding create-identity screen.
  ///
  /// In en, this message translates to:
  /// **'Create your identity'**
  String get onboardingCreateIdentityTitle;

  /// Primary call-to-action on the onboarding create-identity screen.
  ///
  /// In en, this message translates to:
  /// **'Create My Identity'**
  String get onboardingCreateIdentityCta;

  /// Loading label shown while the user's keypair is being generated.
  ///
  /// In en, this message translates to:
  /// **'Setting things up…'**
  String get onboardingCreateIdentityLoading;

  /// Busy label on the onboarding button while Haven makes the new account findable so others can invite it (can take up to a minute). Also read by screen readers as the progress indicator's label. Keep it short: it sits on one button next to a spinner.
  ///
  /// In en, this message translates to:
  /// **'Finishing setup…'**
  String get onboardingFinishingSetup;

  /// Error shown on the last onboarding step when Haven could not make the new account findable within a minute (no connection, or no relay accepted it). The button below then reads 'Retry' (commonRetry) and tries again without creating a new account. Must not name a technical cause or blame the user.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t finish setting up your account. Check your connection and try again.'**
  String get onboardingFinishSetupError;

  /// Error on the last onboarding step, instead of onboardingFinishSetupError, when a relay refused the new account's details because of this phone's clock and no relay accepted them. The button below reads 'Retry' (commonRetry) and tries again without creating a new account. Do not write 'all relays'. 'Automatic date and time' uses the same words as clockSkewBodyRejected. Must not blame the user, and states no number.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t finish setting up your account, because relays reject the time on this phone. Turn on automatic date and time in system settings, then try again.'**
  String get onboardingFinishSetupClockError;

  /// Secondary affordance text inviting the user to import an existing key instead of creating one.
  ///
  /// In en, this message translates to:
  /// **'Already have a key?'**
  String get onboardingCreateIdentityImportPrompt;

  /// Link text (emphasised) that navigates from create-identity to the import-key screen.
  ///
  /// In en, this message translates to:
  /// **'Import it instead'**
  String get onboardingCreateIdentityImportLink;

  /// Snackbar message shown when identity creation fails.
  ///
  /// In en, this message translates to:
  /// **'Something went wrong creating your identity. Please try again.'**
  String get onboardingCreateIdentityError;

  /// Title of the onboarding import-key screen.
  ///
  /// In en, this message translates to:
  /// **'Import your existing key'**
  String get onboardingImportTitle;

  /// Helper text on the onboarding import-key screen explaining the expected input.
  ///
  /// In en, this message translates to:
  /// **'Paste the secret key you backed up from another Haven-compatible app.'**
  String get onboardingImportBody;

  /// Text-field hint on the import-key screen showing the expected key format (bech32 nsec prefix). A technical format placeholder, intentionally English (not translated).
  ///
  /// In en, this message translates to:
  /// **'nsec1…'**
  String get onboardingImportHint;

  /// Primary call-to-action on the onboarding import-key screen.
  ///
  /// In en, this message translates to:
  /// **'Import'**
  String get onboardingImportCta;

  /// Loading label shown while an existing key is being imported.
  ///
  /// In en, this message translates to:
  /// **'Importing…'**
  String get onboardingImportLoading;

  /// Validation error shown when the import input does not look like a valid secret key (nsec). Use the same term for 'secret key' as onboardingImportBody.
  ///
  /// In en, this message translates to:
  /// **'That doesn’t look like a valid secret key. Please check and try again.'**
  String get onboardingImportInvalid;

  /// Generic error shown when importing an existing key fails.
  ///
  /// In en, this message translates to:
  /// **'We couldn’t import that key. Please check and try again.'**
  String get onboardingImportError;

  /// Text-field hint on the onboarding display-name screen showing an example name.
  ///
  /// In en, this message translates to:
  /// **'e.g. Alex'**
  String get onboardingDisplayNameHint;

  /// Snackbar message shown when saving the display name fails.
  ///
  /// In en, this message translates to:
  /// **'Couldn’t save that name. Please try again.'**
  String get onboardingDisplayNameError;

  /// Snackbar shown at the end of onboarding when the profile photo the user picked could not be saved on this device. Onboarding still completes without it. Says nothing about publishing or the network: the failure is local. 'Settings' and 'Identity' name the app's own Settings screen and its Identity page; use the same words this locale's Haven UI uses for those two titles.
  ///
  /// In en, this message translates to:
  /// **'Your photo couldn’t be saved. You can add it later in Settings, under Identity.'**
  String get onboardingPhotoNotSaved;

  /// Caption below the avatar circle on the onboarding create-identity screen, inviting the user to optionally add a profile photo. Shown only when no photo has been chosen yet.
  ///
  /// In en, this message translates to:
  /// **'Add a photo (optional)'**
  String get onboardingAddPhotoOptional;

  /// Generic button that dismisses a dialog or sheet without taking the action.
  ///
  /// In en, this message translates to:
  /// **'Cancel'**
  String get commonCancel;

  /// Generic action that opens an OS settings screen for Haven (e.g. to grant notifications, change location permission, or exclude Haven from battery optimization).
  ///
  /// In en, this message translates to:
  /// **'Open settings'**
  String get commonOpenSettings;

  /// Title of the main Settings hub page (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Settings'**
  String get settingsTitle;

  /// Title of the Identity tile on the Settings hub, opening the identity/profile/keys page.
  ///
  /// In en, this message translates to:
  /// **'Identity'**
  String get settingsIdentityTitle;

  /// Title of the Relays tile on the Settings hub, opening the relay settings page.
  ///
  /// In en, this message translates to:
  /// **'Relays'**
  String get settingsRelaysTitle;

  /// Title of the Location tile on the Settings hub, opening the location settings page.
  ///
  /// In en, this message translates to:
  /// **'Location'**
  String get settingsLocationTitle;

  /// Subtitle of the Location tile on the Settings hub while the background-sharing setting is ON. Driven by backgroundSharingProvider and by nothing else: it reports the SETTING, never whether the service is currently alive, so it must not be reworded into a health or liveness claim. It is the one standing at-a-glance signal that background sharing is on, because a confirmed-Always iPhone shows no blue bar. Must not name a platform or an OS indicator (blue bar, arrow): one hub line cannot qualify either, and both differ per platform and per authorization tier. Keep this locale's term for background sharing identical to locationSettingsToggleTitle's.
  ///
  /// In en, this message translates to:
  /// **'Background sharing on'**
  String get settingsLocationSubtitleOn;

  /// Subtitle of the Location tile on the Settings hub while the background-sharing setting is OFF. True on BOTH platforms in that state: Haven shares only while it is open. Reports the SETTING, not service health. Must name the app, must not name a platform or an OS indicator, and must not promise that sharing resumes by itself.
  ///
  /// In en, this message translates to:
  /// **'Only while Haven is open'**
  String get settingsLocationSubtitleOff;

  /// Title of the Map style tile on the Settings hub, opening the map-style picker.
  ///
  /// In en, this message translates to:
  /// **'Map style'**
  String get settingsMapStyleTitle;

  /// Title of the About tile on the Settings hub, opening the About page.
  ///
  /// In en, this message translates to:
  /// **'About'**
  String get settingsAboutTitle;

  /// Title of the Settings hub row that opens the Diagnostic report page, and of that page's app bar. A diagnostic report is a short technical summary of the app's state that the user may choose to share in a bug report.
  ///
  /// In en, this message translates to:
  /// **'Diagnostic report'**
  String get diagnosticReportTitle;

  /// First paragraph of the Diagnostic report page, above the report text. Explains what the report is for and why the report text below stays in English in every language (it is read by the app's maintainers). Do not translate the report text itself; only this explanation.
  ///
  /// In en, this message translates to:
  /// **'A short summary of how sharing, invitations and relays are working on this device, to add to a bug report. The report itself is in English so the Haven team can read it.'**
  String get diagnosticReportIntro;

  /// Second paragraph of the Diagnostic report page, a privacy promise the code guarantees: the report holds no names, locations, cryptographic keys or relay server addresses, and the app never sends it; only the user decides whether to copy and share it. Translate every item in the list and keep both sentences as firm statements. Do not soften 'never sends it anywhere' (for example to 'usually does not' or 'tries not to'), and do not add items the sentence does not name.
  ///
  /// In en, this message translates to:
  /// **'The report contains no names, locations, keys or relay addresses. Haven never sends it anywhere — you choose who sees it.'**
  String get diagnosticReportPrivacy;

  /// Screen-reader label of the progress indicator shown on the Diagnostic report page while the report is being put together on the device. Nothing is sent while this shows.
  ///
  /// In en, this message translates to:
  /// **'Preparing the report'**
  String get diagnosticReportBuilding;

  /// Button label on the Diagnostic report page. Copies the report text shown above it to the device clipboard; it does not send or share it.
  ///
  /// In en, this message translates to:
  /// **'Copy report'**
  String get diagnosticReportCopy;

  /// Confirmation shown briefly after the user copies the diagnostic report to the clipboard.
  ///
  /// In en, this message translates to:
  /// **'Report copied'**
  String get diagnosticReportCopied;

  /// Title of the debug-only switch tile that toggles the on-screen log overlay (visible only in debug builds).
  ///
  /// In en, this message translates to:
  /// **'Debug Log Overlay'**
  String get settingsDebugOverlayTitle;

  /// Subtitle under the debug log overlay switch tile.
  ///
  /// In en, this message translates to:
  /// **'Show log output on screen'**
  String get settingsDebugOverlaySubtitle;

  /// Title of the relay settings page (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Relays'**
  String get relaySettingsTitle;

  /// Title of the empty state shown on the relay settings page when no identity exists yet.
  ///
  /// In en, this message translates to:
  /// **'No Identity'**
  String get relaySettingsNoIdentityTitle;

  /// Message of the empty state shown on the relay settings page when no identity exists yet.
  ///
  /// In en, this message translates to:
  /// **'Create an identity first to manage relays.'**
  String get relaySettingsNoIdentityMessage;

  /// Empty-state message shown when the user's identity could not be loaded on the relay settings page.
  ///
  /// In en, this message translates to:
  /// **'Failed to load identity.'**
  String get relaySettingsLoadIdentityError;

  /// Heading of the Inbox relays section on the relay settings page.
  ///
  /// In en, this message translates to:
  /// **'My Inbox Relays'**
  String get relaySettingsInboxTitle;

  /// Heading of the KeyPackage relays section on the relay settings page.
  ///
  /// In en, this message translates to:
  /// **'My KeyPackage Relays'**
  String get relaySettingsKeyPackageTitle;

  /// Heading of the Profile relays section on the relay settings page. This is a local-only category (kind-0 profile lookups/publish), kept separate from the Inbox and KeyPackage categories.
  ///
  /// In en, this message translates to:
  /// **'My Profile Relays'**
  String get relaySettingsProfileTitle;

  /// Title of the warning banner shown at the top of the Profile relays section when the profile-plane relay pool has underflowed (too few relays remain to safely look up profiles — see ProfilePoolStatusFfi.isUnderflow). Only shown while true; the banner disappears on its own once enough relays are restored.
  ///
  /// In en, this message translates to:
  /// **'Profile lookups paused'**
  String get relaySettingsProfileUnderflowTitle;

  /// Body of the profile-pool-underflow warning banner, paired with relaySettingsProfileUnderflowTitle. States the practical consequence in plain language (stale roster names/photos) rather than the technical cause (contamination-ledger exclusion), matching this page's register elsewhere. The fix is offered by the banner's own button (relaySettingsProfileUnderflowRestoreButton), not restated here.
  ///
  /// In en, this message translates to:
  /// **'Too few Profile relays remain, so members\' names and photos will stop updating.'**
  String get relaySettingsProfileUnderflowMessage;

  /// Button in the profile-pool-underflow warning banner; calls CircleManagerFfi.restoreDefaultProfileRelays() (non-destructive: adds back missing curated profile relays, keeps the user's own additions). Deliberately worded more specifically than relaySettingsRestoreDefaults (that label is used at two call sites on this same page: the section-level destructive wipe-and-reset-to-exactly-defaults action behind a confirmation dialog, and the non-destructive empty-category top-up action): reusing the identical short label here would give a screen-reader user, or anyone scanning the page while this banner is visible, differently-behaving controls with the same name. Keep this button's wording distinguishable from relaySettingsRestoreDefaults in every locale.
  ///
  /// In en, this message translates to:
  /// **'Restore default profile relays'**
  String get relaySettingsProfileUnderflowRestoreButton;

  /// Empty-state message shown when a relay category's list could not be loaded.
  ///
  /// In en, this message translates to:
  /// **'Failed to load relays.'**
  String get relaySettingsLoadRelaysError;

  /// Button that opens the sheet to add a new relay to a category.
  ///
  /// In en, this message translates to:
  /// **'Add relay'**
  String get relaySettingsAddRelay;

  /// Button/action that replaces the current relays with Haven's defaults.
  ///
  /// In en, this message translates to:
  /// **'Restore defaults'**
  String get relaySettingsRestoreDefaults;

  /// Snackbar shown when adding a relay fails for an unexpected reason.
  ///
  /// In en, this message translates to:
  /// **'Failed to add relay.'**
  String get relaySettingsAddRelayError;

  /// Snackbar shown when removing a relay fails for an unexpected reason.
  ///
  /// In en, this message translates to:
  /// **'Failed to remove relay.'**
  String get relaySettingsRemoveRelayError;

  /// Title of the confirmation dialog shown before restoring default relays.
  ///
  /// In en, this message translates to:
  /// **'Restore default relays?'**
  String get relaySettingsRestoreTitle;

  /// Body of the restore-defaults confirmation dialog, pluralised on the number of relays currently configured in the category.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{Your current 1 relay will be replaced with Haven\'s defaults. This cannot be undone.} other{Your current {count} relays will be replaced with Haven\'s defaults. This cannot be undone.}}'**
  String relaySettingsRestoreBody(int count);

  /// Confirm button in the restore-default-relays dialog.
  ///
  /// In en, this message translates to:
  /// **'Restore'**
  String get relaySettingsRestoreConfirm;

  /// Snackbar confirming that the default relays were restored.
  ///
  /// In en, this message translates to:
  /// **'Defaults restored.'**
  String get relaySettingsRestoreSuccess;

  /// Snackbar shown when restoring default relays fails.
  ///
  /// In en, this message translates to:
  /// **'Failed to restore defaults.'**
  String get relaySettingsRestoreError;

  /// Tooltip on the trash button that removes a specific relay row. {url} is the relay host (a technical address, intentionally English).
  ///
  /// In en, this message translates to:
  /// **'Remove {url}'**
  String relaySettingsRemoveTooltip(String url);

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): Haven is asking this relay what it has. Shown as a dashed circle.
  ///
  /// In en, this message translates to:
  /// **'Checking'**
  String get relaySettingsStatusChecking;

  /// What a screen reader says for one status symbol on a relay row of the Relay settings page: which of the user's published items it is about, and its exact state, e.g. 'KeyPackage: Published'. A screen reader reads the address and one of these per item as one sentence. Reorder or change the separator if this locale needs it.
  ///
  /// In en, this message translates to:
  /// **'{kind}: {status}'**
  String relaySettingsKindLine(String kind, String status);

  /// Short label shown beside a status symbol on a relay row, and spoken in relaySettingsKindLine: the user's invitation key, kind 30443. Keep this locale's established rendering of 'KeyPackage' (the same term as the KeyPackage section title).
  ///
  /// In en, this message translates to:
  /// **'KeyPackage'**
  String get relaySettingsKindKeyPackage;

  /// Short label shown beside a status symbol on a relay row, and spoken in relaySettingsKindLine: the user's published list of their KeyPackage relays (kind 10002), which inviters read to find the KeyPackage. 'relay' is a Nostr term of art — keep this locale's established rendering.
  ///
  /// In en, this message translates to:
  /// **'Relay list'**
  String get relaySettingsKindRelayList;

  /// Short label shown beside a status symbol on a relay row, and spoken in relaySettingsKindLine: the user's published list of their Inbox relays (kind 10050), where others send invitations. Use the same word for 'Inbox' as the Inbox section title.
  ///
  /// In en, this message translates to:
  /// **'Inbox list'**
  String get relaySettingsKindInboxList;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): this relay has the current version of the item. Shown as a green check.
  ///
  /// In en, this message translates to:
  /// **'Published'**
  String get relaySettingsPresencePublished;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): this relay answered and does not have the item. Shown as a red cross. Distinct from relaySettingsPresenceNoAnswer, where the relay did not answer.
  ///
  /// In en, this message translates to:
  /// **'Missing'**
  String get relaySettingsPresenceMissing;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): this relay has an older version of the item that Haven replaces. Shown as a red cross.
  ///
  /// In en, this message translates to:
  /// **'Old version'**
  String get relaySettingsPresenceOutdated;

  /// Section title on the Relay settings page for the public relays others search to find the user. Read-only: the user cannot edit this list. 'relays' is a Nostr term of art — keep this locale's established rendering.
  ///
  /// In en, this message translates to:
  /// **'Lookup relays'**
  String get relaySettingsLookupTitle;

  /// Note on the Relay settings page while the one-time notice that this update reset the relay settings is unanswered: Haven publishes the user's relay settings (their relay lists) and invitation key (the key others need to invite them) only after the user presses Continue on that notice or comes back from Relay settings. This is a promise the code keeps, so keep its scope exact, as in storageResetAcknowledgeFailed: do NOT widen it to 'nothing is published' — the public profile, invitations the user sends and location still go out. Reuse this locale's wording of storageResetAcknowledgeFailed's middle sentence.
  ///
  /// In en, this message translates to:
  /// **'Haven won’t publish your relay settings or invitation key until you continue past the relay settings notice'**
  String get relaySettingsPublishingHeld;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): Haven has not asked this relay about the item yet in this session. Shown as a dashed circle, like relaySettingsStatusChecking.
  ///
  /// In en, this message translates to:
  /// **'Not checked'**
  String get relaySettingsStatusNotChecked;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): Haven has sent the item to this relay and is waiting for the relay to confirm it. Shown as an up arrow inside a moving ring.
  ///
  /// In en, this message translates to:
  /// **'Publishing…'**
  String get relaySettingsPresencePublishing;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): Haven sent the item and this relay answered that it will not keep it. Shown as a red cross, like relaySettingsPresenceMissing. 'it' is the item named before it (KeyPackage, Relay list or Inbox list).
  ///
  /// In en, this message translates to:
  /// **'Relay refused it'**
  String get relaySettingsPresenceRefused;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): the relay did not have the item, Haven sent it, and the relay never confirmed it kept it. Shown as a red cross. Not a refusal: keep it distinct from relaySettingsPresenceRefused.
  ///
  /// In en, this message translates to:
  /// **'Relay didn\'t confirm'**
  String get relaySettingsPresenceUnconfirmed;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): the relay did not answer, or did not finish answering, so Haven cannot tell whether it has the item. Shown as an amber question mark. Not an error: distinct from relaySettingsPresenceMissing, where the relay answered and lacks the item.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t check'**
  String get relaySettingsPresenceNoAnswer;

  /// Exact state of one item on a relay row (spoken inside relaySettingsKindLine, and shown when the user taps the symbol): Haven is not publishing this item for now; a note on the page says why (relaySettingsPublishingHeld, relaySettingsHeldNoRelays or relaySettingsHeldNotYetPublished). Shown as a pause symbol.
  ///
  /// In en, this message translates to:
  /// **'On hold'**
  String get relaySettingsPresenceHeld;

  /// Tooltip and screen-reader name of the circled question-mark button beside each section title on the Relay settings page; it opens a panel explaining that section. {section} is that section's title exactly as shown (e.g. relaySettingsInboxTitle). Reorder if this locale needs it.
  ///
  /// In en, this message translates to:
  /// **'About {section}'**
  String relaySettingsInfoTooltip(String section);

  /// Inbox relays info panel, paragraph 1 of 5: what these relays are for. Written for readers with no technical background. 'relay' is a Nostr term of art: keep this locale's established rendering.
  ///
  /// In en, this message translates to:
  /// **'When someone invites you to a circle, the invitation is delivered to these relays. Relays are independent servers that pass messages along. Haven checks them for new invitations.'**
  String get relaySettingsInboxInfoWhat;

  /// Inbox relays info panel, paragraph 2 of 5: what Haven stores on these relays (the kind-10050 inbox list) and that a copy goes to the lookup relays. 'Sealed so that only you can open them' refers to the gift-wrap encryption to the user's own key; it is a privacy promise tracked in docs/privacy/privacy_invariants.json. Do not strengthen it to 'nobody can see you received an invitation'.
  ///
  /// In en, this message translates to:
  /// **'Haven keeps your inbox list here. It is a short public note that says which relays are your inbox, so people know where to send invitations. A copy also goes to the lookup relays further down this page. Invitations are sealed so that only you can open them.'**
  String get relaySettingsInboxInfoKeeps;

  /// Inbox relays info panel, paragraph 3 of 5: why the list is kept on each relay, and that each row's symbol says whether that relay has the current version.
  ///
  /// In en, this message translates to:
  /// **'People using Haven look up your inbox list on the lookup relays, and other apps may look for it on your own relays, so Haven keeps a copy on both. Each row shows whether that relay has the current version.'**
  String get relaySettingsInboxInfoMissing;

  /// Inbox relays info panel, paragraph 4 of 5: what the user can do (removing the last relay on the list is refused, so the list never becomes empty through a removal), plus the disclosure that every relay on this list is public and linked to their account (privacy manifest disclosure). 'asks it to delete' is deliberate: a relay may ignore the request, so never translate it as 'deletes'.
  ///
  /// In en, this message translates to:
  /// **'You can add relays you trust and remove ones you no longer want. Haven won\'t let you remove the last relay on this list. Every relay on this list is public: anyone can see it in your inbox list. When you remove a relay, Haven asks it to delete your old list.'**
  String get relaySettingsInboxInfoActions;

  /// Inbox relays info panel, paragraph 5 of 5, shown in smaller type for experts. 'Nostr', 'kind 10050' and 'kind 1059' are intentionally English identifiers: keep them in Latin script.
  ///
  /// In en, this message translates to:
  /// **'For the technically curious: your inbox list is a Nostr event of kind 10050, and invitations arrive as gift-wrapped events of kind 1059.'**
  String get relaySettingsInboxInfoTechnical;

  /// KeyPackage relays info panel, paragraph 1 of 5. Introduces 'invitation key' (the term relaySettingsPublishingHeld and storageResetAcknowledgeFailed use) as the plain name of the KeyPackage. Keep this locale's established rendering of 'KeyPackage'. Correct only by omission: never add 'public profile', 'your profile is published' or 'name and photo' (privacy manifest forbidden additions).
  ///
  /// In en, this message translates to:
  /// **'To add you to a circle, the person inviting you needs your invitation key, called a KeyPackage. Haven keeps it on these relays so people can invite you even while your phone is off.'**
  String get relaySettingsKeyPackageInfoWhat;

  /// KeyPackage relays info panel, paragraph 2 of 5: the two items stored here (kind 30443 KeyPackage, kind 10002 relay list). 'goes only to the relays on this list' is an exact promise: do not reword it as 'is never on a lookup relay', because one relay can be on both lists. Correct only by omission: never add 'public profile', 'your profile is published' or 'name and photo'.
  ///
  /// In en, this message translates to:
  /// **'Haven keeps two things here: your KeyPackage, and your relay list, a short public note that says which relays hold your KeyPackage. A copy of the relay list also goes to the lookup relays. Your KeyPackage goes only to the relays on this list. After it has been used, Haven replaces it with a fresh one, and it renews it from time to time.'**
  String get relaySettingsKeyPackageInfoKeeps;

  /// KeyPackage relays info panel, paragraph 3 of 5: what each row's symbols say, and what a missing or old KeyPackage means. 'may not be able to' is deliberate: keep it a possibility, not a certainty.
  ///
  /// In en, this message translates to:
  /// **'Each row shows whether that relay has your current KeyPackage and relay list. If a relay is missing your KeyPackage, or holds an old one Haven has replaced, people who look for it there may not be able to invite you.'**
  String get relaySettingsKeyPackageInfoMissing;

  /// KeyPackage relays info panel, paragraph 4 of 5: user actions (removing the last relay on the list is refused, so the list never becomes empty through a removal) plus the disclosure that the list is public (privacy manifest disclosure). 'asks it to delete' is deliberate: a relay may ignore the request, so never translate it as 'deletes'.
  ///
  /// In en, this message translates to:
  /// **'You can add or remove relays. Haven won\'t let you remove the last relay on this list. Every relay on this list is public: anyone can see it in your relay list. When you remove a relay, Haven asks it to delete your old relay list.'**
  String get relaySettingsKeyPackageInfoActions;

  /// KeyPackage relays info panel, paragraph 5 of 5, smaller type. 'Marmot', 'NIP-65', 'kind 30443' and 'kind 10002' are intentionally English identifiers: keep them in Latin script.
  ///
  /// In en, this message translates to:
  /// **'For the technically curious: the KeyPackage is a Marmot event of kind 30443, and the relay list is a NIP-65 event of kind 10002.'**
  String get relaySettingsKeyPackageInfoTechnical;

  /// Profile relays info panel, paragraph 1 of 5: what these relays carry (the public profile) and that member profiles are read from them. Says what happens when the user saves; never add that Haven keeps the profile up to date by itself.
  ///
  /// In en, this message translates to:
  /// **'When you save a name or photo, Haven sends your public profile to these relays. Haven also looks up other members\' names and photos here.'**
  String get relaySettingsProfileInfoWhat;

  /// Profile relays info panel, paragraph 2 of 5: the profile is public; the photo is hosted elsewhere and the profile only links to it.
  ///
  /// In en, this message translates to:
  /// **'Anyone can look up your profile on these relays. Your photo itself is stored on a separate photo server, and your profile holds its web address.'**
  String get relaySettingsProfileInfoKeeps;

  /// Profile relays info panel, paragraph 3 of 5. 'keeps this list on your phone and never publishes it' is a privacy promise tracked in docs/privacy/privacy_invariants.json: keep it exact. Keep 'other apps can copy it elsewhere': the profile is public. The warning sentence refers to the triangle icon of relaySettingsProfileContaminationTooltip.
  ///
  /// In en, this message translates to:
  /// **'Haven sends your profile only to these relays, which it keeps apart from the relays that carry your invitations. Because your profile is public, other apps can copy it elsewhere. Haven keeps this list on your phone and never publishes it. A relay here that also carries your other Haven traffic is marked with a warning.'**
  String get relaySettingsProfileInfoPrivacy;

  /// Profile relays info panel, paragraph 4 of 5: the built-in relays are not removable, and why Profile rows carry no status symbols. Must not suggest that the user needs to check or retry anything, and must not hint at work done in the background.
  ///
  /// In en, this message translates to:
  /// **'You can add relays. Haven\'s built-in profile relays can\'t be removed, because Haven always adds them back. This section shows no symbol for each relay; your Identity page shows the profile you saved.'**
  String get relaySettingsProfileInfoActions;

  /// Profile relays info panel, paragraph 5 of 5, smaller type. 'Nostr', 'kind 0' and 'Blossom' are intentionally English identifiers: keep them in Latin script.
  ///
  /// In en, this message translates to:
  /// **'For the technically curious: your profile is a Nostr event of kind 0, and the photo is stored on a Blossom server.'**
  String get relaySettingsProfileInfoTechnical;

  /// Lookup relays info panel, paragraph 1 of 5: what lookup (discovery) relays are; built into Haven.
  ///
  /// In en, this message translates to:
  /// **'Lookup relays are well-known public relays where apps look for someone\'s relays when they know only that person\'s account. Haven chose them, and they are the same for everyone who uses Haven. Haven also uses them to find the people you invite.'**
  String get relaySettingsLookupInfoWhat;

  /// Lookup relays info panel, paragraph 2 of 5: what is copied here and why, including that a private relay named in the lists becomes visible (privacy manifest disclosure). Keep 'unchanged' and the private-relay sentence. 'In this role' matters: a lookup relay that is also on the user's own lists also holds what those sections describe.
  ///
  /// In en, this message translates to:
  /// **'So that someone who knows only your account can still invite you, Haven copies your inbox list and your relay list here, unchanged. If those lists name a private relay, that name is visible here too. In this role, Haven copies only those two lists here. Some lookup relays are also Haven\'s default inbox and KeyPackage relays; while they are on your lists, they also hold what those sections describe.'**
  String get relaySettingsLookupInfoKeeps;

  /// Lookup relays info panel, paragraph 3 of 5: what each row's symbols say, the consequence of a missing list, and why the same relay can show different items in different sections.
  ///
  /// In en, this message translates to:
  /// **'Each row shows whether that relay has the current version of both lists. If a lookup relay is missing them or has old versions, people who search there may not find you. A relay can appear in more than one section; each section shows only what that role needs.'**
  String get relaySettingsLookupInfoMissing;

  /// Lookup relays info panel, paragraph 4 of 5: the list is read-only. Use the same words for 'inbox' and 'KeyPackage' as the section titles.
  ///
  /// In en, this message translates to:
  /// **'This list is built into Haven, so you can\'t change it here. You control the inbox and KeyPackage lists above.'**
  String get relaySettingsLookupInfoActions;

  /// Lookup relays info panel, paragraph 5 of 5, smaller type. The kind numbers are intentionally English identifiers: keep them in Latin script.
  ///
  /// In en, this message translates to:
  /// **'For the technically curious: Haven copies your kind 10050 and kind 10002 events to these relays; kind 30443 goes only to your KeyPackage relays.'**
  String get relaySettingsLookupInfoTechnical;

  /// Heading of the symbol legend at the end of the Inbox, KeyPackage and Lookup info panels.
  ///
  /// In en, this message translates to:
  /// **'What the symbols mean'**
  String get relaySettingsLegendTitle;

  /// Legend line beside the green check symbol. Start with the same word as relaySettingsPresencePublished.
  ///
  /// In en, this message translates to:
  /// **'Published: this relay has the current version.'**
  String get relaySettingsLegendCurrent;

  /// Legend line beside the up arrow in a moving ring. Start with the same word as relaySettingsPresencePublishing.
  ///
  /// In en, this message translates to:
  /// **'Publishing: Haven has sent it and is waiting for the relay to confirm.'**
  String get relaySettingsLegendPublishing;

  /// Legend line beside the dashed circle, which stands for both relaySettingsStatusChecking and relaySettingsStatusNotChecked.
  ///
  /// In en, this message translates to:
  /// **'Checking, or not checked yet: Haven is asking the relay what it has, or has not asked it yet.'**
  String get relaySettingsLegendChecking;

  /// Legend line beside the red cross, which stands for four states (relaySettingsPresenceMissing, relaySettingsPresenceOutdated, relaySettingsPresenceRefused, relaySettingsPresenceUnconfirmed). 'It' is the KeyPackage or the list the cross stands beside. The times are promises the code keeps: keep 'about', the two intervals with the KeyPackage's 10 minutes before the lists' 30, 'while it is open' and 'each time it starts', where 'it' is Haven. Haven checks at those times and sends only what the relay still needs. The background sentence is about the KeyPackage only, never the lists. 'Allowed to restart sharing on its own' is one fixed term, worded the same in every text that uses it: background sharing is on, both location-sharing notices are accepted (the background one in its current version), Haven has the location permission it needs to work while closed ('Allow all the time' on Android 11 or newer, any location access on older Android, 'Always' on iPhone), and on Android neither the user nor Haven itself has stopped Haven's sharing since Haven was last opened, as far as Haven can tell. In the term, 'it' is always Haven. 'May wait longer': the wait grows with each refusal or missing answer; state no number. Never add that the user does not need to do anything: a relay that always refuses stays this way until it is replaced.
  ///
  /// In en, this message translates to:
  /// **'Not on this relay yet: it is missing, it is an old version, the relay refused it, or the relay didn\'t confirm. Tap a symbol to see which. Haven checks each time it starts. While it is open, it also checks about every 10 minutes for your KeyPackage and about every 30 minutes for your lists. If the relay still needs it, Haven sends it again. If a relay refused your KeyPackage or didn\'t confirm it, Haven may wait longer before sending it again. Haven can also send your KeyPackage in the background when Haven is allowed to restart sharing on its own. If one of your relays keeps showing this, you can replace it.'**
  String get relaySettingsLegendNotOnRelay;

  /// Line of the KeyPackage legend with no symbol of its own. Always shown, whatever the state: it does not say this phone's clock is or was wrong, so keep it conditional ('if') and keep 'may'. 'Ahead' is a clock showing a later time than the real one; a slow clock does not cause this, so do not write 'wrong'. 'The time this phone showed then' is the wrong, later time at the moment the KeyPackage was made. Correcting the clock does not end the wait, so never write 'until the clock is right'; state no number. 'Published' is the word relaySettingsPresencePublished uses.
  ///
  /// In en, this message translates to:
  /// **'If this phone\'s clock was ahead when your KeyPackage was made, others may not be able to invite you at first, even where your KeyPackage shows as published. They may have to wait until the real time reaches the time this phone showed then.'**
  String get relaySettingsLegendKeyPackageClock;

  /// Legend line beside the amber question mark. Start with the same words as relaySettingsPresenceNoAnswer. Not an error: nothing is known to be wrong.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t check: the relay didn\'t answer, perhaps because you\'re offline or it\'s down. Haven asks again at its next check.'**
  String get relaySettingsLegendNoAnswer;

  /// Legend line beside the pause symbol. Start with the same words as relaySettingsPresenceHeld.
  ///
  /// In en, this message translates to:
  /// **'On hold: Haven isn\'t publishing this for now. A note on this page says why.'**
  String get relaySettingsLegendHeld;

  /// Note on the Relay settings page, shown once, while one or both of the user's relay lists (Inbox, KeyPackage) are empty, so Haven publishes nothing for them; it must read true whether one list or both are empty. Each section offers 'Restore defaults' (relaySettingsRestoreDefaults).
  ///
  /// In en, this message translates to:
  /// **'Haven has nowhere to publish a list above that has no relays. Restore defaults on each empty list to publish it again.'**
  String get relaySettingsHeldNoRelays;

  /// Note on the Relay settings page while one of the user's relay lists is held back by a setting stored by an older version of Haven, which opening this page turns on. Neutral: there is nothing for the user to switch or do.
  ///
  /// In en, this message translates to:
  /// **'Haven hasn\'t published one of your relay lists yet. It does so at its next check.'**
  String get relaySettingsHeldNotYetPublished;

  /// Screen-reader announcement on the Relay settings page when Haven has finished checking and publishing to the relays. {count} is how many relays have an item that is not confirmed up to date (missing, old, refused, not confirmed, could not be checked, or on hold). Never names a relay.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =0{Relay check finished. Everything is up to date.} =1{Relay check finished. 1 relay isn\'t confirmed up to date.} other{Relay check finished. {count} relays aren\'t confirmed up to date.}}'**
  String relaySettingsCheckSettled(int count);

  /// Screen-reader announcement when a relay the user has just added has been checked and has every item it should hold. {relay} is the relay's address as shown on its row.
  ///
  /// In en, this message translates to:
  /// **'{relay} is up to date.'**
  String relaySettingsAddedRelayUpToDate(String relay);

  /// Screen-reader announcement when a relay the user has just added has been checked and an item there is not confirmed up to date. {relay} is the relay's address as shown on its row.
  ///
  /// In en, this message translates to:
  /// **'{relay} isn\'t confirmed up to date. Its row says why.'**
  String relaySettingsAddedRelayNotUpToDate(String relay);

  /// Title of the empty state shown when a relay category has no relays.
  ///
  /// In en, this message translates to:
  /// **'No relays configured'**
  String get relaySettingsEmptyTitle;

  /// Message of the empty state shown when a relay category has no relays.
  ///
  /// In en, this message translates to:
  /// **'You need at least one relay so others can reach you. Tap below to restore Haven defaults.'**
  String get relaySettingsEmptyMessage;

  /// Short tooltip on the warning icon shown next to a Profile-relay row whose URL is also one of the user's circle relays or inbox relays. Advisory only — never blocks adding or keeping the relay.
  ///
  /// In en, this message translates to:
  /// **'Also carries other Haven traffic'**
  String get relaySettingsProfileContaminationTooltip;

  /// Full screen-reader label for the Profile-relay contamination warning icon, naming the relay so the warning reads sensibly out of visual context. {url} is the relay host (a technical address, intentionally English).
  ///
  /// In en, this message translates to:
  /// **'Warning: {url} also carries your other Haven traffic, so this relay could link your profile to that traffic'**
  String relaySettingsProfileContaminationSemantics(String url);

  /// Warning line under an inbox relay's address on the Relay settings page when, at the last check, that relay refused to let Haven read the user's invitations (it answered, but would not hand them over). Stay neutral about why: never say the relay is broken, never mention signing in or passwords. Read together with the address and the row's other lines as one sentence by a screen reader.
  ///
  /// In en, this message translates to:
  /// **'This relay didn\'t let Haven read your invitations. Remove it, or add another relay.'**
  String get relaySettingsInboxRefused;

  /// Short tooltip on the warning icon next to an inbox relay that refused to let Haven read the user's invitations at the last check.
  ///
  /// In en, this message translates to:
  /// **'Didn\'t let Haven read invitations'**
  String get relaySettingsInboxRefusedTooltip;

  /// Full screen-reader label for the warning icon next to an inbox relay that refused to let Haven read the user's invitations, naming the relay so the warning reads sensibly out of visual context. {url} is the relay host (a technical address, intentionally English).
  ///
  /// In en, this message translates to:
  /// **'Warning: {url} didn\'t let Haven read your invitations'**
  String relaySettingsInboxRefusedSemantics(String url);

  /// Title of the warning banner at the top of the Inbox relays section when, at the last check, every inbox relay refused to let Haven read the user's invitations. Past tense: it reports the last check. Never mention signing in or passwords.
  ///
  /// In en, this message translates to:
  /// **'None of your inbox relays let Haven read your invitations'**
  String get relaySettingsInboxAllRefusedTitle;

  /// Body of the banner titled relaySettingsInboxAllRefusedTitle. A 'Restore defaults' button follows (relaySettingsRestoreDefaults), which replaces the inbox list with Haven's default inbox relays after a confirmation.
  ///
  /// In en, this message translates to:
  /// **'Invitations sent to you won\'t reach you until one of your inbox relays lets Haven read them. Restore the defaults, or add another relay.'**
  String get relaySettingsInboxAllRefusedMessage;

  /// Title of the location settings page (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Location'**
  String get locationSettingsTitle;

  /// Snackbar shown after the user turns off background location sharing.
  ///
  /// In en, this message translates to:
  /// **'Background sharing disabled'**
  String get locationSettingsDisabledSnack;

  /// Snackbar shown after the user turns on background location sharing.
  ///
  /// In en, this message translates to:
  /// **'Background sharing enabled'**
  String get locationSettingsEnabledSnack;

  /// Snackbar shown when background sharing cannot be enabled because the Android notification permission was denied.
  ///
  /// In en, this message translates to:
  /// **'Background sharing needs a notification so Android keeps it running. It\'s off for now. Enable notifications for Haven to turn it on.'**
  String get locationSettingsNotificationDeniedSnack;

  /// Snackbar shown when background sharing was enabled but Android battery optimization may still pause it.
  ///
  /// In en, this message translates to:
  /// **'On. Battery optimization may pause sharing on some phones. Exclude Haven from battery optimization to keep it reliable.'**
  String get locationSettingsBatteryOptSnack;

  /// Android-only advisory shown on the location settings page, under the background-sharing toggle, for as long as the user has background sharing ON but has NOT granted Haven the battery-optimization exemption (the one-off snackbar locationSettingsBatteryOptSnack said the same thing once, at the moment they declined; this line persists so the state is discoverable later). It renders beside an 'Open settings' button that opens the system battery-optimization screen. Accuracy limits, both directions: it MUST NOT say sharing IS stopped or broken — on most phones an ongoing foreground service keeps running fine, and claiming a fault the user cannot see would train them to ignore the line; and it MUST keep 'some phones', because the real risk is vendor battery managers (Samsung, Xiaomi and similar), not stock Android Doze, which a foreground service already survives. 'Battery optimization' is Android's own settings-screen wording — use the term your locale's Android system settings use, not a literal translation, so the user can find the screen.
  ///
  /// In en, this message translates to:
  /// **'Battery optimization is still on for Haven. Some phones use it to stop background sharing without warning. Exclude Haven to keep sharing reliable.'**
  String get locationSettingsBatteryOptNote;

  /// Android-only advisory on the location settings page, shown under the background-sharing toggle while background sharing is ON and Android reports that it restricts Haven's background work (ActivityManager.isBackgroundRestricted: the 'Restricted' battery option on Android 12+, 'Background restriction' on Android 9 to 11). It renders above an 'Open settings' button (commonOpenSettings) that opens Haven's app-details page in system settings, where the battery setting lives. Accuracy limits: under this restriction Android runs no jobs or alarms for Haven and lets no foreground service start while Haven is not on screen, so sharing that is running can be stopped and is not restarted after a reboot, an update or a kill. Say 'may' for both — never that sharing IS stopped (a service already running can keep going) and never a promise that lifting it guarantees anything. 'battery' points at the battery entry of the app-details page: use the word your locale's Android settings show there, lower case as a common noun unless your language capitalizes nouns. Keep the restriction about battery use, which is how Android itself names it, not about location.
  ///
  /// In en, this message translates to:
  /// **'Android is restricting Haven\'s battery use in the background, so sharing may stop and may not start again by itself. You can change this in Haven\'s app settings, under battery.'**
  String get locationSettingsAndroidBackgroundRestrictedNote;

  /// iPhone-only advisory on the location settings page, shown under the background-sharing toggle while background sharing is ON and iOS reports Background App Refresh as denied for Haven (turned off for Haven, or turned off for every app). It is NOT shown when iOS reports it restricted by Screen Time or device management: Apple's backgroundRefreshStatus documentation says not to warn the user then, because they cannot change it. Nor is it shown while Low Power Mode is on, which greys the setting out (developers report the status then reads denied) and has its own note, locationSettingsIosLowPowerNote. It renders above an 'Open settings' button (commonOpenSettings) that opens Haven's page in iOS Settings. It deliberately gives no instruction to turn the setting on and no promise about what turning it on does. Accuracy limits: with Background App Refresh off, iOS suppresses the background launches Haven relies on to resume sharing after it is closed, so 'may not' is the honest strength — never 'will not', and never a promise that turning it on makes iOS start Haven. 'Background App Refresh' is the name of the iOS setting: use your locale's exact iOS label so the user can find it. 'closed' covers both a user swipe and iOS ending Haven itself.
  ///
  /// In en, this message translates to:
  /// **'Background App Refresh is off for Haven, so iOS may not start Haven again in the background after it has been closed.'**
  String get locationSettingsIosBackgroundRefreshNote;

  /// iPhone-only advisory on the location settings page, shown under the background-sharing toggle while background sharing is ON and Low Power Mode is on (ProcessInfo.isLowPowerModeEnabled). It has no button: iOS offers apps no way to open the Low Power Mode setting, which the user finds in Settings > Battery or Control Center. Accuracy limits: Low Power Mode turns Background App Refresh off for every app while it is on, so iOS may not start Haven in the background after it has been closed; say 'may not', never 'will not', and do not say that sharing has stopped (it keeps going while Haven runs). 'Low Power Mode' and 'Background App Refresh' are iOS setting names: use your locale's exact iOS labels.
  ///
  /// In en, this message translates to:
  /// **'Low Power Mode is on. It pauses Background App Refresh, so iOS may not start Haven again in the background until Low Power Mode is off.'**
  String get locationSettingsIosLowPowerNote;

  /// Generic snackbar shown when toggling background sharing fails unexpectedly.
  ///
  /// In en, this message translates to:
  /// **'Something went wrong'**
  String get locationSettingsErrorSnack;

  /// Framing paragraph at the top of the location settings page, shown on both platforms and followed, in the same block, by one platform paragraph: on Android locationSettingsIntroAndroid or locationSettingsIntroAndroidNoUpdateResume (by Android version), on iPhone locationSettingsIntroIos (never more than one). It sits ABOVE the background-sharing switch, so 'the switch below' points at it. The last sentence warns in the dangerous direction on both platforms: a swipe does not turn background sharing off (Android: the foreground service has no android:stopWithTask, so it survives the swipe; iPhone: a location relaunch may resume sharing after a force-quit, owner-directed 2026-11-26). It says 'turn this setting off', not 'stop sharing', because on iPhone under 'While Using the App' closing Haven does stop sharing. Keep the platform detail out of this string: it belongs in the platform keys.
  ///
  /// In en, this message translates to:
  /// **'Haven shares your location with your circles whenever the app is open. Turn this on and your circles keep seeing it while Haven is in the background. Swiping Haven away does not turn this setting off; only the switch below does.'**
  String get locationSettingsIntro;

  /// Android only, on Android 10 or older and Android 14 or newer, and whenever the platform's status cannot be read (only the platform's own resumesAfterUpdate false selects locationSettingsIntroAndroidNoUpdateResume: text that wrongly says sharing stays stopped is the dangerous error): rendered right after locationSettingsIntro on the location settings page; locationSettingsIntroAndroidNoUpdateResume replaces it on Android 11-13. One claim per sentence. Sentence 1: the foreground service survives a swipe out of recents (no android:stopWithTask). Sentence 2: after a normal restart (Android shut down properly) or an update, Haven's own receiver restarts the publishing service only when it may use location all the time (ACCESS_BACKGROUND_LOCATION, Android 11+); on Android 10 or older (minSdk 24) any foreground location grant is enough, which the parenthesis says because a user there who believed sharing stopped would still be broadcasting. 'normally' is load-bearing. Sentence 3: without that grant, or after a restart with no proper shutdown (a sudden power loss or a crash, after which Haven cannot tell whether the user stopped it first), nothing restarts sharing and Haven posts a notification that reopens it; never claim the service restarts then. Sentence 4: that notification comes once for each reason, not at every restart or update (owner decision 2026-12-12), so the user must not wait for it. Sentence 5: after Android's own Stop (the active-apps list) or Force stop, nothing of Haven's runs until the user opens it; use the button names your locale's Android shows, and never let it read as Haven's own switch, which opening Haven does not turn back on. Do not add any claim about recovery from a system or low-memory kill. 'all the time' echoes Android's own 'Allow all the time' option; use your locale's wording for it.
  ///
  /// In en, this message translates to:
  /// **'Sharing keeps going when you swipe Haven away. After your phone restarts normally or Haven updates, sharing starts again by itself if Haven may use your location all the time (on Android 10 or older, if Haven may use your location at all). If it may not, or if your phone switched off suddenly or crashed, sharing stays stopped and Haven shows a notification you can tap to resume. Haven shows that notification only once for each reason, not every time. If you use Android\'s Stop or Force stop on Haven, sharing stays stopped until you open it.'**
  String get locationSettingsIntroAndroid;

  /// Android 11-13 only (the platform reports resumesAfterUpdate false; an unreadable status shows locationSettingsIntroAndroid instead): rendered right after locationSettingsIntro in place of locationSettingsIntroAndroid (never both). The same sentences, except that an update never starts sharing again on these versions: they record the kill of an update the same way as the user's Stop, so Haven cannot tell them apart and starts nothing (owner decision 2026-12-12). That is why 'if Haven updates' sits in sentence 3, with the other cases in which sharing stays stopped and the notification is posted, and why sentence 2 names only a normal restart. No Android 10 parenthesis: every version this text is for needs 'all the time'. Sentences 4 and 5 as in locationSettingsIntroAndroid.
  ///
  /// In en, this message translates to:
  /// **'Sharing keeps going when you swipe Haven away. After your phone restarts normally, sharing starts again by itself if Haven may use your location all the time. If it may not, if Haven updates, or if your phone switched off suddenly or crashed, sharing stays stopped and Haven shows a notification you can tap to resume. Haven shows that notification only once for each reason, not every time. If you use Android\'s Stop or Force stop on Haven, sharing stays stopped until you open it.'**
  String get locationSettingsIntroAndroidNoUpdateResume;

  /// iPhone only: rendered right after locationSettingsIntro on the location settings page. Own sharing starts again after Haven is closed ONLY under 'Always' (iOS never relaunches a While-Using app), only once protected data is readable after a restart (nothing runs before the first unlock), and only when iOS chooses to start Haven in the background, so 'iOS decides when' and 'it is not guaranteed' are load-bearing. Since owner decision D4 (2026-11-28) a process iOS starts in the background resumes it at the first location update it receives, and iOS hands Haven one at every background start: after the user moves (a significant change of about 500 m, or leaving a 200 m region) AND when iOS refreshes apps in the background, which needs no movement at all. So 'even if you have not moved' is load-bearing in the first sentence: never say or imply there that sharing starts again only once the user has moved. The swipe sentence (owner decision 2026-12-11) narrows that for a swipe-away: iOS then normally blocks background launches except a region exit, which needs movement (a background processing task may still run, undocumented), so it says sharing can STILL start again by itself — the user must never believe a swipe stops sharing — but that iOS usually waits until they have moved a few hundred metres. It is the only sentence that may state that wait. A sentence that names Haven being closed must carry, in that same sentence, either that sharing stops or the whole condition ('Always', that no movement is needed, that iOS decides), the swipe sentence excepted as above: a lint test judges each sentence alone. It must carry the same claim as locationDisclosureBackgroundIos, the consent sentence (a lint test ties them), including both things that wake Haven, moving a few hundred metres and iOS refreshing apps in the background, and the swipe-away sentence. Never claim timer-cadence sharing after a close. The quoted 'Always' and 'While Using the App' are the labels iOS Settings shows; use your locale's iOS labels. 'metres' is British spelling, matching this file.
  ///
  /// In en, this message translates to:
  /// **'With location set to \'Always\', sharing can start again by itself after Haven is closed, even if you have not moved; iOS decides when, so it is not guaranteed. iOS can wake Haven after you have moved a few hundred metres, and also when it refreshes apps in the background. If you swipe Haven away, sharing can still start again by itself, but iOS usually waits until you have moved a few hundred metres. After your phone restarts, this happens only once you have also unlocked it. With \'While Using the App\', sharing stops when Haven is closed and starts again when you open it.'**
  String get locationSettingsIntroIos;

  /// Title of the background-sharing toggle tile.
  ///
  /// In en, this message translates to:
  /// **'Share in background'**
  String get locationSettingsToggleTitle;

  /// Subtitle of the background-sharing toggle tile. MUST NOT say "when the app is closed": what happens after Haven is closed differs by platform and by permission (an Android restart needs 'all the time' location; an iPhone resumes only under 'Always', when iOS starts Haven in the background, and not guaranteed), and one tile line has no room to qualify it. locationSettingsIntro and its platform sentence (locationSettingsIntroAndroid / locationSettingsIntroIos), directly ABOVE the toggle, are the one place that is stated.
  ///
  /// In en, this message translates to:
  /// **'Keep sharing while Haven runs in the background'**
  String get locationSettingsToggleSubtitle;

  /// iOS-only note shown when background sharing is on but the location permission is only 'While Using the App' (it renders behind sharingEnabled && iosLimited, and iosLimited is false off iOS, so its claims need only be true on iPhone). Sentence order is state, limit, what 'Always' changes, indicator consequence. Sentence 1: While-Using IS enough for background sharing while Haven keeps running, and the blue location bar is mandatory OS behaviour then (QA1965); keep the fragment 'with your current permission', which six widget tests locate. Sentence 2: iOS never relaunches a While-Using app, so a closed Haven shares nothing until it is opened. Sentence 3: what 'Always', set for Haven in Settings, changes since owner decision D4 (2026-11-28): a background start by iOS resumes the user's own sharing, and one can come with no movement at all (a background app refresh), so it says 'even if you have not moved' and that iOS decides (never promise it). It names no distance: movement is not required, and a distance here would read as a condition. It states the consequence rather than urging the reader to choose 'Always'. Sentence 4: under a confirmed 'Always' with Precise Location on the bar can give way to the status-bar arrow; 'may' because on iOS 15/16, a provisional or iOS 17 'Always', or with Precise Location off, the bar stays. 'the bar' is an anaphor for the 'blue location bar' of sentence 1, and the arrow is the one locationSettingsIosIndicatorArrow names. No 'pause' or 'timer' word. Use your locale's iOS labels for 'Always'.
  ///
  /// In en, this message translates to:
  /// **'Sharing keeps working in the background with your current permission, and iOS shows its blue location bar at the top of the screen while it does. If Haven is closed, sharing stops until you open it again. With \'Always\' for Haven in Settings, sharing can start again by itself after Haven is closed, even if you have not moved; iOS decides when. Under \'Always\', iOS may show its location arrow in the status bar instead of the bar.'**
  String get locationSettingsIosLimitedNote;

  /// Standing advisory on the location settings page, both platforms, while background sharing is on and the user accepted a background disclosure OLDER than this platform's resume needs (before version 2 on Android; before version 3 on iPhone, where version 3 added sharing that starts again without movement) — including after they chose 'Not now' when it was re-shown. Without it the intro above would be false for this reader in the reassuring direction: it says sharing starts again by itself, and for them it does not. It must not say sharing is off or broken: it keeps working while Haven runs, exactly as before. Paired with locationSettingsResumeConsentAction, which re-opens the notice.
  ///
  /// In en, this message translates to:
  /// **'Background sharing is on. If it stops, for example when your phone restarts, Haven will not start it again by itself until you agree to the updated background-sharing notice.'**
  String get locationSettingsResumeConsentNote;

  /// Button under locationSettingsResumeConsentNote that re-opens the updated background-sharing notice. A short verb phrase; 'notice' is the dialog the user is asked to agree to.
  ///
  /// In en, this message translates to:
  /// **'Review notice'**
  String get locationSettingsResumeConsentAction;

  /// Android 11+ advisory on the location settings page while background sharing is on, the current background disclosure is accepted, and Haven does not hold 'all the time' location (re-read on every return to the page). {optionLabel} is Android's own localized label for that option (getBackgroundPermissionOptionLabel, or locationBackgroundAllTimeOptionFallback when the OS gives none): keep it quoted and never translate it. True in all three sentences: without it a reboot or update cannot restart sharing; it then stays stopped until the user opens Haven (tapping the notification opens it); and the notification for this reason is posted once, not at every reboot or update (owner decision 2026-12-12), so 'only the first time' is load-bearing — never promise a notification each time. (It is also hidden if the user muted Haven's notifications or the 'Sharing reminders' channel; not stated.) Must not say sharing is stopped now: it keeps working while Haven runs. Paired with locationSettingsAndroidAllTimeAction, a button that shows the disclosure and then Android's permission page.
  ///
  /// In en, this message translates to:
  /// **'Haven\'s location permission is not set to \'{optionLabel}\', so sharing will not start again by itself after your phone restarts or Haven updates. It stays stopped until you open Haven. Haven reminds you with a notification only the first time.'**
  String locationSettingsAndroidAllTimeNote(String optionLabel);

  /// Button under locationSettingsAndroidAllTimeNote. It first shows the location disclosure, then, on Agree, Android's location permission page (or Haven's App info page when Android no longer shows it), so it is not 'Open settings'. A short verb phrase.
  ///
  /// In en, this message translates to:
  /// **'Change permission'**
  String get locationSettingsAndroidAllTimeAction;

  /// Fallback for the {optionLabel} placeholder of locationBackgroundAllTimeStep and locationSettingsAndroidAllTimeNote, used only when Android does not report its own label. Use the exact label your locale's Android location-permission page shows for the 'all the time' option.
  ///
  /// In en, this message translates to:
  /// **'Allow all the time'**
  String get locationBackgroundAllTimeOptionFallback;

  /// Android-only heading above the reliability guidance card.
  ///
  /// In en, this message translates to:
  /// **'OS settings for reliability'**
  String get locationSettingsAndroidHeader;

  /// Android-only reliability guidance about the persistent notification permission.
  ///
  /// In en, this message translates to:
  /// **'Haven needs a persistent notification so Android keeps the background service alive. If you denied the notification permission, open Settings and allow notifications for Haven.'**
  String get locationSettingsAndroidNotification;

  /// Android-only reliability guidance about excluding Haven from battery optimization. The arrow-separated path is a navigation breadcrumb; 'Unrestricted' is the battery option's label on stock Android and Samsung (it used to read 'Allow all the time', which is the LOCATION permission's label and now appears in Haven's location step, so the two must not share a name). Use the label your locale's Android battery screen shows.
  ///
  /// In en, this message translates to:
  /// **'For reliable background sharing, also exclude Haven from battery optimization. Go to Settings → Apps → Haven → Battery → Unrestricted.'**
  String get locationSettingsAndroidBattery;

  /// Android-only vendor-specific reliability guidance (Samsung/Xiaomi). 'Samsung', 'Xiaomi', and the menu paths are intentionally English brand/menu names.
  ///
  /// In en, this message translates to:
  /// **'On Samsung devices, remove Haven from \"Sleeping apps\" (Device care → Battery → Background usage limits). On Xiaomi, enable Autostart for Haven.'**
  String get locationSettingsAndroidVendors;

  /// FIRST of the two sentences of the iOS-only reliability card, which renders ONLY under IosAuthStatus.always — never under denied/notDetermined/restricted/unknown, whose users have no session to describe. The card composes, in this order: this base, then exactly ONE of locationSettingsIosIndicatorArrow / locationSettingsIosIndicatorBar, and nothing else, so a screen reader hears session → indicator as one paragraph. The indicator sentence is chosen by the session handler's own indicatorRequested — the predicate the native indicator flag is set from — and never by the authorization tier, by alwaysConfirmed alone (a confirmed 'Always' with Precise Location off keeps the bar) nor by backgroundActivitySessionHeld: a provisional 'Always' reports .authorizedAlways while the OS still treats the app as While-In-Use, and CLBackgroundActivitySession is iOS 17+, so on the iOS 15/16 floor of the deployment target nothing is ever held while the blue bar is up. Because this sentence renders under BOTH indicator states it MUST NOT name any indicator — no 'blue', no 'arrow', no 'indicator', and not the phrase 'blue location bar' (the bare word 'bar' is fine; the arrow sentence has to say 'status bar'). It must make no battery promise either — 'low-power' is banned, because the session runs at GPS accuracy whenever the user is moving or the screen is on — and must invent no pause or timer, neither of which Haven has. The accuracy tier is deliberately NOT user-visible copy: while stationary in the background the session drops to roughly 100 m accuracy and returns to GPS accuracy on movement.
  ///
  /// In en, this message translates to:
  /// **'While background sharing is on, Haven keeps a location session running so your circles keep seeing you.'**
  String get locationSettingsIosGuidance;

  /// SECOND sentence of the iOS reliability card, selected when the session handler reports indicatorRequested false — a CONFIRMED 'Always' with Precise Location on, which holds no CLBackgroundActivitySession. HavenBackgroundSessionHandler gates that session on !alwaysConfirmed and HavenLocationStreamHandler clears showsBackgroundLocationIndicator from indicatorRequested (!alwaysConfirmed, or Precise Location off), the value this sentence is selected on, so for this user the status-bar arrow and the Location Services listing are the only signals left, and the card must not promise a blue bar that is not there. Must name the arrow AND the status bar it appears in; must never say 'blue' or 'blue location bar'. The second half says what the Location Services listing TELLS this reader, not merely that Haven appears in it: iOS keeps the same arrow glyph beside an app that has recently used location (Apple documents a grey arrow for the last 24 hours), so the reader learns ONE symbol and can check afterwards, in the one place that survives the moment. 'for a while afterwards' is deliberately unquantified — Apple owns that window, not Haven — and no timestamp is promised, because the Location Services row carries a glyph and not a time (the timestamped view is the separate App Privacy Report, which is off by default). 'small' was dropped: it described nothing the reader can act on. 'its' is kept, matching locationSettingsIosIndicatorBar's 'its blue location bar' — the possessive is what marks both signals as the OS's own rather than something Haven draws. The Settings wording stays tier-neutral and uses only the OS's own localized 'Location Services' name: the deployment target is iOS 15, which has Settings → Privacy → Location Services, while iOS 16+ moved it under 'Privacy & Security' — a version split no localizer can resolve. Any breadcrumb uses '→', which screen readers speak, never '›', which they skip.
  ///
  /// In en, this message translates to:
  /// **'iOS shows its location arrow in the status bar while Haven uses your location, and keeps that same arrow next to Haven in Location Services for a while afterwards.'**
  String get locationSettingsIosIndicatorArrow;

  /// SECOND sentence of the iOS reliability card, selected when the session handler reports indicatorRequested true — every reading in which the blue bar is on screen: a confirmed 'Always' with Precise Location off (accuracy writes then have no effect, so the handler keeps asking for the indicator, Apple's other way to keep the session running), a provisional 'Always' (reported as .authorizedAlways while the OS still treats the app as While-In-Use), an iOS 17 'Always' (no diagnostics API, so never confirmed), the iOS 15/16 floor of the deployment target (where no CLBackgroundActivitySession can exist and showsBackgroundLocationIndicator, set from indicatorRequested, is the only thing raising the bar), and every 'Always' should the confirmed-Always policy ever be withdrawn — which is why this key is also that rollback's version of the card. It NAMES the authorization instead of pointing at it: an earlier version said 'with this permission', and since the page never displays the authorization tier that phrase had no antecedent anywhere on the screen (locationSettingsIosLimitedNote's 'your current permission' works only because that note IS about the permission). Naming it is safe here and only here — this key renders exclusively under IosAuthStatus.always, so every reader of it holds 'Always', and 'Always' is the word iOS Settings shows them (a provisional 'Always' displays that way too). It states the tier and never urges granting it: that advice belongs to the While-In-Use note, and here it would ask a reader for a permission they already have. It must also not OPEN with the connector locationSettingsIosGuidance opens with — the two are read as one paragraph, and 'While ... . While ...' stutters; the reviewer wave already made this repair in es (Mientras → Cuando) and pt (Enquanto → Quando), and the other ten locales never had it. ONE noun everywhere for what the user sees, 'blue location bar', never 'indicator' or 'pill', so the words match the thing on screen. The bar is mandatory OS behaviour in this posture and cannot be turned off, so the sentence states it rather than offering it as a choice.
  ///
  /// In en, this message translates to:
  /// **'With your \'Always\' permission, iOS shows its blue location bar at the top of the screen while Haven uses your location.'**
  String get locationSettingsIosIndicatorBar;

  /// Heading of the in-app location disclosure dialog (LocationDisclosureDialog), shown before the OS permission prompt — once during onboarding, and again when the user turns on 'Share in background' on the Location settings page. This dialog is Google Play's required Prominent Disclosure and the record of the user's consent, so its register is plain and factual, never promotional. The heading only names the subject: every checkable claim lives in the paragraphs below it (locationDisclosureWhy / How / Sharing / BackgroundAndroid / BackgroundIos / Manage). Keep it to a short noun phrase — it is an AlertDialog title read aloud first by a screen reader — and never make it a question or an instruction.
  ///
  /// In en, this message translates to:
  /// **'Sharing your location'**
  String get locationDisclosureTitle;

  /// FIRST paragraph of the location disclosure dialog: WHY Haven uses location and WHAT it uses — the device's PRECISE location, shown live on the map to the circles the user picked. Play requires the disclosure to name the data and the purpose before the runtime prompt appears, so keep both halves: what is shown to whom, and which permission that needs. 'precise' is the permission actually requested and must not be softened to 'your location'. Plain, present-tense description of what the app does; it makes no promise about the background, which locationDisclosureBackgroundAndroid / locationDisclosureBackgroundIos state separately and only in the background scope.
  ///
  /// In en, this message translates to:
  /// **'Haven shows your live location to the people in the circles you choose, and shows you theirs on the map. To do this, Haven needs permission to use your device’s precise location.'**
  String get locationDisclosureWhy;

  /// SECOND paragraph of the location disclosure dialog: HOW the data is protected, and every third party it reaches. An earlier version ended 'never Haven, and never any other entity.' That was false, and false inside the artefact that records consent: encrypted location transits third-party relays (for a new circle, up to three that Haven picks at random from a curated pool of public operators; for a circle another app created, the relays it was created with; for a circle an older Haven version created, the invited members' inbox relays at the time) that also see the user's network address, and drawing the map sends tile coordinates derived from circle members' positions to an outside map provider. A Prominent Disclosure has to name third-party transmission, not deny it — do not reintroduce an absolute here. The Stadia Maps sentence REPORTS their policy; it does not vouch for it. Haven cannot observe what a third party does with a request, and nothing in this tree re-checks stadiamaps.com, so a flat 'Stadia Maps does not sell your data' would state as Haven's own fact something Haven has no standing to know. Keep the attributed shape ('Stadia Maps says … — its own policy, which Haven cannot enforce'): it stays true whatever Stadia later changes, while still disclosing the third-party sharing Play requires. Do not collapse it into an unattributed assertion, and translate the attribution as an attribution in this language. Provenance — read at the Stadia Maps privacy policy on 2026-07-29: they do not sell/rent/trade personal information, set no cookies for end users of apps built on their services, and keep server logs ~7-14 days. Their IP-anonymisation commitment covers their ANALYTICS system, NOT API request logs, so this must never be shortened to a 'no logging' or 'anonymous' claim, which would be false. Uses the precise term 'end-to-end encrypted' (consistent with the iOS usage strings), never the softer onboarding phrasing.
  ///
  /// In en, this message translates to:
  /// **'Your location is end-to-end encrypted on your device, so only the members of the circles you choose can read it, not Haven. Haven runs no servers of its own: your encrypted updates pass through independent relays run by other people, which see your network address but never where you are. Drawing the map asks Stadia Maps for the areas around you and your circle, so it learns roughly where that is, but never your name, your key, or who is in your circles. Stadia Maps says it does not sell or trade personal information, sets no cookies on your device, and keeps server logs for about two weeks — its own policy, which Haven cannot enforce.'**
  String get locationDisclosureHow;

  /// THIRD paragraph of the location disclosure dialog: WHEN sharing happens, and the only way to stop it. Always shown, unlike the background sentence and locationDisclosureManage, which render only when background sharing is being requested. Foreground sharing is unconditional and there is no pause control anywhere in Haven, so a dialog that offered only the background toggle as 'control' would advertise a switch while withholding the main behaviour. All three facts are load-bearing: that it is automatic, that nothing pauses it, and that leaving the circle is the remedy. 'every couple of minutes' is deliberately approximate — the publish cadence is jittered — so do not translate it into an exact interval.
  ///
  /// In en, this message translates to:
  /// **'While Haven is open and you are in a circle, your location is sent automatically every couple of minutes. There is no pause. To stop sharing with a circle, leave it.'**
  String get locationDisclosureSharing;

  /// Background-use sentence of the location disclosure dialog on ANDROID, rendered only when background sharing is being requested, and the Play prominent disclosure that immediately precedes Haven's runtime request for ACCESS_BACKGROUND_LOCATION. Says 'uses' rather than the Play sample's 'collects': Haven transmits location only as end-to-end-encrypted messages and keeps no central copy. 'even when the app is closed or not in use' is the Play sample's own wording and is true on Android: the foreground service survives a swipe (no android:stopWithTask) and publishes on its own timer, and it can start again by itself after a normal restart and, except on Android 11-13, after an update, with 'all the time' location (any location grant on Android 10 or older) — never after the user's own Stop or Force stop, nor after a sudden power loss or a crash (locationSettingsIntroAndroid states the cases). Keep all three Play elements: the data (location), that the use is background, and the purpose. Covered by background-disclosure version 2. This sentence is FALSE on iOS, which is why locationDisclosureBackgroundIos exists; never merge the two.
  ///
  /// In en, this message translates to:
  /// **'This app uses location data to enable sharing with your circles even when the app is closed or not in use.'**
  String get locationDisclosureBackgroundAndroid;

  /// Background-use sentence of the location disclosure dialog on iOS (consent record, background-disclosure version 3: changing what it claims requires bumping kBackgroundDisclosureVersion; splitting a sentence without changing the claim does not. Version 2 said sharing started again only once the user had moved, which owner decision D4, 2026-11-28, made false. Recorded exception: on 2026-12-11 the owner narrowed the swipe-away claim WITHOUT a version bump, because the change only narrows a resume claim and adds no behaviour, so a version-3 consent still covers it; a change that widens what Haven does still needs a bump). Sentence 1 keeps the three Play elements: the data, that the use is background, and the purpose. The rest states exactly when Haven resumes the user's OWN sharing after it is closed, one condition per sentence: only under 'Always', even if the user has not moved, and only when iOS decides, so not guaranteed (sentence 2, which names the closed state and so must carry the whole condition itself: a lint test judges each sentence alone); what wakes Haven in the background — moving a few hundred metres, and iOS refreshing apps in the background, which needs no movement (sentence 3); after a swipe-away, sharing can still start again by itself, but iOS usually waits for movement (sentence 4); never before the first unlock after a restart (sentence 5). Sentence 4 exists for two facts at once. The dangerous direction: a user must never believe that swiping Haven away stops sharing, so it keeps 'can still start again by itself'. The narrowing: after a swipe-away iOS normally blocks background launches except a region exit, which needs movement, and a background processing task that may still run is undocumented, so 'usually waits until you have moved' is honest where the general 'even if you have not moved' would overstate it. 'even if you have not moved' is what version 3 added and stays in sentence 2: never say or imply there that sharing waits for movement; only the swipe sentence states the usual wait. The last sentence states the While-Using limit, because iOS never relaunches a While-Using app. It must carry the same claim as locationSettingsIntroIos (a lint test ties them). The quoted labels are the ones iOS Settings shows; use your locale's iOS labels. 'swipe Haven away' is closing it from the app switcher; use the everyday phrase your locale uses for that.
  ///
  /// In en, this message translates to:
  /// **'This app uses location data to enable sharing with your circles even when Haven is in the background and you are not using it. If location is set to \'Always\', sharing can start again by itself after Haven is closed, even if you have not moved; iOS decides when, so it is not guaranteed. iOS can wake Haven after you have moved a few hundred metres, and also when it refreshes apps in the background. If you swipe Haven away, sharing can still start again by itself, but iOS usually waits until you have moved a few hundred metres. After a restart, this happens only once you have also unlocked your phone. With \'While Using the App\', sharing stops when Haven is closed and stays stopped until you open it again.'**
  String get locationDisclosureBackgroundIos;

  /// Closing line of the location disclosure dialog, rendered only when background sharing is being requested (onboarding setup and the Settings toggle): the user stays in control and can withdraw this consent. It is a claim about a control that must really exist — the 'Share in background' toggle on the Location settings page — so the arrow-separated path is a navigation breadcrumb naming that screen and must match the labels this locale uses for it (see locationSettingsTitle). It is about BACKGROUND sharing only: foreground sharing has no off switch, which locationDisclosureSharing states, so never widen this to 'turn sharing off'.
  ///
  /// In en, this message translates to:
  /// **'You can turn background sharing off at any time in Settings → Location.'**
  String get locationDisclosureManage;

  /// Affirmative button of the location disclosure dialog: tapping it records the user's consent and is the only path to the OS permission prompt. Records consent and asserts nothing about behaviour. A short verb in this language's own convention for an affirmative dialog action, never a bare 'OK' (which does not read as agreement) and never a phrase that re-states the promise.
  ///
  /// In en, this message translates to:
  /// **'Agree'**
  String get locationDisclosureAgree;

  /// Dismissal button of the location disclosure dialog: it declines consent and asserts nothing about behaviour. 'Not now' rather than 'Cancel' or 'No': declining is not an error and the user can return to this dialog later, so the label must stay neutral and leave the door open. It is the safe default — a back gesture or any other dismissal is treated as this button, never as consent.
  ///
  /// In en, this message translates to:
  /// **'Not now'**
  String get locationDisclosureNotNow;

  /// Lead paragraph of the location disclosure dialog in re-confirm mode only: shown once to a user with background sharing on whose accepted background disclosure is older than this platform's resume needs (before version 2 on Android; before version 3 on iPhone, so it also reaches an iPhone user who accepted version 2: for them what changed is that sharing can now also start again without movement, which 'in the cases described below' points at). Platform-neutral; the platform detail is in the background sentence below it. It says 'after it has stopped', never 'after it is closed': on Android a swipe does not stop sharing and a force-stop never restarts it, so 'closed' would mislead there, while 'stopped ... until you open Haven' is true on both platforms. It names the dismissal button verbatim, so 'Not now' must be your locale's locationDisclosureNotNow. It must NOT say that 'Not now' turns sharing off or stops it: background sharing keeps working while Haven runs; only the start-again-by-itself is withheld.
  ///
  /// In en, this message translates to:
  /// **'Background sharing has changed since you turned it on. Haven can now start sharing again by itself after it has stopped, for example after your phone restarts, in the cases described below. If you choose \'Not now\', background sharing keeps working as before, but after it has stopped, it stays stopped until you open Haven.'**
  String get locationDisclosureUpdateLead;

  /// Android 11+ only. A paragraph of the background location disclosure (Android version 2), shown only when Haven requests ACCESS_BACKGROUND_LOCATION immediately after Agree (Play's prominent-disclosure rule), so 'Next' is literal. Reworded 2026-12-12 without a disclosure-version bump because it now promises less (the version rule bumps only on a widening). 'the screen Android opens' is true of both screens it may be: Android's location permission page, or Haven's App info page when Android no longer shows that page. {optionLabel} is Android's own localized label for the option (getBackgroundPermissionOptionLabel): keep it quoted and never translate it. With it, sharing CAN start again by itself after a restart ('can': not after a sudden power loss or a crash), and after an update only on Android 14 or newer: Android 11-13 record an update's kill the same way as the user's Stop, so Haven starts nothing then. Without it, sharing keeps working until a restart or update and then stays stopped until the user opens Haven. It does not promise the notification, which comes once for each reason. No promise about a force-stop.
  ///
  /// In en, this message translates to:
  /// **'Next, on the screen Android opens, set Haven\'s location permission to \'{optionLabel}\' so sharing can start again by itself after your phone restarts, and on Android 14 or newer after Haven updates. If you don\'t, sharing keeps working until your phone restarts or Haven updates, and then it stays stopped until you open Haven.'**
  String locationBackgroundAllTimeStep(String optionLabel);

  /// Text of the Android ongoing foreground-service notification while background sharing is on and Haven is in the background. This is the ONE surface a user sees for as long as Haven runs behind other apps, so it must state exactly what Haven is doing and nothing more: it sends this device's location and receives the circles' locations, and it also sends and receives the circles' own changes (someone added or removed, new relays, new keys, invitations). Keep sending AND receiving, and location AND circle updates. Do not shorten it to 'sharing your location', and do not add a promise about what happens if the system closes Haven. It is a statement about the app's activity, not an instruction to the user. Paired with the notification title 'Haven', which stays the untranslated product name. The same text is kept by hand in haven/android/app/src/main/res/values[-<language>]/strings.xml (fgs_notification_sharing): change both together.
  ///
  /// In en, this message translates to:
  /// **'Haven is sending and receiving location and circle updates'**
  String get fgsNotificationSharing;

  /// Title of the Android notification posted when sharing does not start again by itself after a reboot or an app update, or after Android ended the sharing service and Haven may not start it again: Haven lacks what it needs ('all the time' location, location access, or acceptance of the updated background notice), Android refused the start, or Haven cannot tell whether the user stopped it (a restart with no proper shutdown, such as a sudden power loss or a crash, or an update on Android 11-13). Posted once for each reason, not at every reboot or update (owner decision 2026-12-12), and, once Android has recorded it, not after the user's own Stop or Force stop. States the state, not blame. Mirrored verbatim into the Android string resources values*/strings.xml (android_resume_notice_title), which a test holds equal to this entry per locale. No identifiers of any kind.
  ///
  /// In en, this message translates to:
  /// **'Location sharing has stopped'**
  String get androidResumeNoticeTitle;

  /// Body of the Android notification titled androidResumeNoticeTitle (posted once for each reason): the remedy. True as written: the tap opens Haven, and the visible app starts the sharing service. Mirrored verbatim into values*/strings.xml (android_resume_notice_body), held equal by a test.
  ///
  /// In en, this message translates to:
  /// **'Tap to open Haven and resume sharing your location with your circles.'**
  String get androidResumeNoticeBody;

  /// Name of the Android notification channel that carries the 'tap to resume sharing' notice (androidResumeNoticeTitle), posted once for each reason. Android shows it only in system Settings > Notifications, where the user can mute the channel; it names the kind of notification, not its content. Mirrored verbatim into values*/strings.xml (android_resume_notice_channel_name), held equal by a test.
  ///
  /// In en, this message translates to:
  /// **'Sharing reminders'**
  String get androidResumeNoticeChannelName;

  /// Text of the same Android foreground-service notification when Haven could not hand its encrypted-messaging session to the service, so the service can neither send nor receive until the user reopens Haven. 'Haven is paused' describes the APP's STATE: it is NOT an imperative ('pause Haven'), NOT the user's own state, and NOT a claim that the user pressed a pause control — Haven has no pause button. The second clause is the remedy and must stay actionable: reopening the app is what repairs this. Keep the state before the remedy, and keep it to one line — Android collapses this notification to a single line, so a translation that buries the state gets truncated away. A user must be able to tell it apart at a glance from fgsNotificationSharing, which is this same notification when the handover DID work.
  ///
  /// In en, this message translates to:
  /// **'Haven is paused — open the app to resume sharing'**
  String get fgsNotificationPaused;

  /// Text of the Android foreground-service notification while Haven is in the FOREGROUND: the service is running, but the app itself is doing the sending and receiving, so this line deliberately claims no background activity. 'open' is the app's STATE — Haven is currently open, in use, on screen. Never the imperative 'open Haven', which would instruct a user who already has it open, and never the 'open' of 'open source'. Very short by design so it survives the collapsed single-line notification without truncation. Contrast with fgsNotificationSharing, shown on this same notification once the app is backgrounded.
  ///
  /// In en, this message translates to:
  /// **'Haven is open'**
  String get fgsNotificationOpen;

  /// Name of the Android notification CHANNEL the foreground-service notification belongs to. Shown in the system settings app (Settings > Apps > Haven > Notifications), in a list beside the app's other categories, and in the 'category' line the user long-presses the notification to reach — never inside Haven itself. So this is settings-page register, not notification register: a SHORT NOUN PHRASE naming a category of notifications, the way an OS settings list labels one. Not a sentence, not an instruction, no final period, and no verb — 'Location Sharing', never 'Haven is sharing your location' or 'Share location'. Keep it short: the system truncates it in a single-line list row. Follow the platform's own convention for this language on capitalization (English title-cases channel names; most languages do not).
  ///
  /// In en, this message translates to:
  /// **'Location Sharing'**
  String get fgsChannelName;

  /// Description of that same Android notification channel, shown as one line of secondary text under fgsChannelName in the system settings app. Answers 'what are the notifications in this category for?' — it describes what the ongoing notification's service DOES, so the user can decide whether to keep the category enabled. Exactly ONE sentence, ending with a period, in the same calm settings-page register as fgsChannelName. 'encrypted' is a factual claim Haven makes everywhere about location data and must survive translation; 'in the background' means while the app is not on screen, not 'secretly'. Do not turn it into an instruction, a warning, or a promise about battery.
  ///
  /// In en, this message translates to:
  /// **'Keeps Haven sharing your encrypted location in the background.'**
  String get fgsChannelDescription;

  /// Title of the map-style settings page (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Map style'**
  String get mapStyleTitle;

  /// Title of the 'Minimal' map-style option (the theme-aware low-detail basemap).
  ///
  /// In en, this message translates to:
  /// **'Minimal'**
  String get mapStyleMinimalTitle;

  /// Subtitle of the 'Minimal' map-style option.
  ///
  /// In en, this message translates to:
  /// **'Calm, low-detail canvas that follows your light or dark theme'**
  String get mapStyleMinimalSubtitle;

  /// Title of the 'Detailed' map-style option (full-colour streets and places).
  ///
  /// In en, this message translates to:
  /// **'Detailed'**
  String get mapStyleDetailedTitle;

  /// Subtitle of the 'Detailed' map-style option.
  ///
  /// In en, this message translates to:
  /// **'Full-colour streets, labels, and places'**
  String get mapStyleDetailedSubtitle;

  /// Title of the 'Outdoors' map-style option (shaded terrain with trails).
  ///
  /// In en, this message translates to:
  /// **'Outdoors'**
  String get mapStyleOutdoorsTitle;

  /// Subtitle of the 'Outdoors' map-style option.
  ///
  /// In en, this message translates to:
  /// **'Shaded terrain with trails and parks'**
  String get mapStyleOutdoorsSubtitle;

  /// Section header above the bundled map-style preview images.
  ///
  /// In en, this message translates to:
  /// **'Preview'**
  String get mapStylePreviewHeader;

  /// Label for the city preview scene on the map-style page.
  ///
  /// In en, this message translates to:
  /// **'City'**
  String get mapStylePreviewCity;

  /// Label for the nature preview scene on the map-style page.
  ///
  /// In en, this message translates to:
  /// **'Nature'**
  String get mapStylePreviewNature;

  /// Accessibility label for a bundled map preview image, naming the scene (City/Nature) and the style.
  ///
  /// In en, this message translates to:
  /// **'Map preview ({scene}): {style}'**
  String mapStylePreviewSemantics(String scene, String style);

  /// Title of the About page (AppBar).
  ///
  /// In en, this message translates to:
  /// **'About'**
  String get aboutTitle;

  /// The app name 'Haven' shown in the About page hero. A brand name, intentionally English (not translated).
  ///
  /// In en, this message translates to:
  /// **'Haven'**
  String get aboutHeroName;

  /// Tagline shown beneath the app name in the About page hero.
  ///
  /// In en, this message translates to:
  /// **'Private and censorship-resistant location sharing.'**
  String get aboutHeroTagline;

  /// List-tile label that opens the bundled open-source license page.
  ///
  /// In en, this message translates to:
  /// **'Open-source licenses'**
  String get aboutLicensesTitle;

  /// Legalese line shown on the bundled license page. 'Haven' and 'MIT License' are intentionally English (brand/license names).
  ///
  /// In en, this message translates to:
  /// **'© 2026 Haven · MIT License'**
  String get aboutLicensesLegalese;

  /// List-tile label linking to OpenStreetMap's 'fix the map' page.
  ///
  /// In en, this message translates to:
  /// **'Report a map issue'**
  String get aboutReportMapIssue;

  /// List-tile label linking to OpenStreetMap's support/donate page. 'OpenStreetMap' is intentionally English (project name).
  ///
  /// In en, this message translates to:
  /// **'Support OpenStreetMap'**
  String get aboutSupportOsm;

  /// Mandatory map-data attribution line. Provider names (Stadia Maps, OpenMapTiles, OpenStreetMap) and 'ODbL' are intentionally English (attribution is verbatim).
  ///
  /// In en, this message translates to:
  /// **'© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\nMap data licensed under ODbL'**
  String get aboutMapAttribution;

  /// Snackbar shown when an external link could not be opened.
  ///
  /// In en, this message translates to:
  /// **'Could not open link'**
  String get aboutLinkOpenError;

  /// Footer line stating the app's license. 'MIT License' is intentionally English (license name).
  ///
  /// In en, this message translates to:
  /// **'Licensed under the MIT License'**
  String get aboutFooterLicense;

  /// Footer line showing the app version, e.g. 'Version 0.1.0'. {version} is a technical version string, intentionally English.
  ///
  /// In en, this message translates to:
  /// **'Version {version}'**
  String aboutFooterVersion(String version);

  /// Two-sentence caption below the relay lists on the Relay settings page, replacing a much longer explainer. Keeps just enough framing to make the 'Inbox' and 'KeyPackage' section headers meaningful. 'relay' is a Nostr term of art — keep this locale's established rendering.
  ///
  /// In en, this message translates to:
  /// **'Haven has no server of its own. Your encrypted updates pass through independent servers called relays, which cannot read your location or your messages.'**
  String get relaySettingsBackendCaption;

  /// Generic button that clears all selected items in a list.
  ///
  /// In en, this message translates to:
  /// **'Clear All'**
  String get commonClearAll;

  /// Member-count label shown under a circle, e.g. '1 member' or '3 members'.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{1 member} other{{count} members}}'**
  String commonMemberCount(int count);

  /// A bare standalone number rendered in the active locale's numbering system (e.g. a notification badge count). {count} is the integer value.
  ///
  /// In en, this message translates to:
  /// **'{count}'**
  String commonNumber(int count);

  /// Title of the Circles page (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Circles'**
  String get circlesTitle;

  /// Tooltip on the button that reloads the list of circles.
  ///
  /// In en, this message translates to:
  /// **'Refresh circles'**
  String get circlesRefreshTooltip;

  /// Snackbar shown when the user taps Create Circle before an identity exists.
  ///
  /// In en, this message translates to:
  /// **'Circle creation requires identity setup first'**
  String get circlesRequiresIdentity;

  /// Label of the button/action that starts creating a new circle.
  ///
  /// In en, this message translates to:
  /// **'Create Circle'**
  String get circlesCreateCta;

  /// Section header above the user's list of circles on the Circles page.
  ///
  /// In en, this message translates to:
  /// **'Your Circles'**
  String get circlesYourCircles;

  /// Title of the empty state shown when the user has no circles.
  ///
  /// In en, this message translates to:
  /// **'No Circles Yet'**
  String get circlesEmptyTitle;

  /// Message of the empty state shown on the Circles page when the user has no circles.
  ///
  /// In en, this message translates to:
  /// **'Create a circle to start sharing your location with trusted friends and family.'**
  String get circlesEmptyMessage;

  /// Message of the empty state shown inside the circles bottom sheet when the user has no circles.
  ///
  /// In en, this message translates to:
  /// **'Create a circle to start sharing your location with trusted contacts.'**
  String get circlesSheetEmptyMessage;

  /// Message shown in the circles bottom sheet when the circle list fails to load.
  ///
  /// In en, this message translates to:
  /// **'Could not load circles'**
  String get circlesLoadError;

  /// Hint shown in the circles bottom sheet when circles exist but none is selected.
  ///
  /// In en, this message translates to:
  /// **'Select a circle to view members'**
  String get circlesSelectToView;

  /// Placeholder shown in the circles bottom sheet when the selected circle has no members.
  ///
  /// In en, this message translates to:
  /// **'No members in this circle'**
  String get circlesNoMembers;

  /// Title of the first circle-creation step where members are selected (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Add Members'**
  String get createCircleTitle;

  /// Header above the chosen-members list showing how many are selected, e.g. 'Selected (3)'.
  ///
  /// In en, this message translates to:
  /// **'Selected ({count})'**
  String createCircleSelectedCount(int count);

  /// Title of the empty state on the add-members step before any member is chosen.
  ///
  /// In en, this message translates to:
  /// **'Add circle members'**
  String get createCircleEmptyTitle;

  /// Message of the empty state on the add-members step explaining how to add members. 'Public key' is the person's Nostr public key (npub): use this locale's established term for it, the same one as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'Search by public key or scan their QR code to add members.'**
  String get createCircleEmptyMessage;

  /// Error shown when the user tries to continue with no valid members selected.
  ///
  /// In en, this message translates to:
  /// **'No valid members to invite'**
  String get createCircleNoValidMembers;

  /// Snackbar shown when a scanned QR code contains no recognizable public key (npub). Use the same term for 'public key' as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'No valid public key found in QR code'**
  String get createCircleNoIdInQr;

  /// Member validation message when every relay that was asked answered and none holds an invitation key for the entered public key. Shown next to a Retry button. Deliberately not certain ('yet'): someone who set up Haven moments ago may not be findable for a minute, so the second sentence invites trying again. Must not say the person does not exist or blame anyone. 'Haven' is intentionally English (brand name). 'Public key' is the person's Nostr public key (npub) the user typed or scanned — use the same term as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'No Haven account found for this public key yet. If they just set up Haven, try again in a minute.'**
  String get memberLookupNotFound;

  /// Member validation message when the lookup could not finish (a relay did not answer, or the network failed), so it is unknown whether the person has a Haven account. Shown next to a Retry button. Must not suggest the person has no account. 'Public key' is the person's Nostr public key (npub) the user typed or scanned — use the same term as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t finish checking this public key. Check your connection and try again.'**
  String get memberLookupIncomplete;

  /// Generic message shown on an unexpected failure: beside a member in the create-circle and add-member lists, and on the Diagnostic report page when the report cannot be put together.
  ///
  /// In en, this message translates to:
  /// **'Something went wrong'**
  String get createCircleSomethingWentWrong;

  /// Title of the second circle-creation step where the circle is named (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Name Your Circle'**
  String get nameCircleTitle;

  /// Summary of how many members will be invited to the new circle.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{1 member will be invited} other{{count} members will be invited}}'**
  String nameCircleMembersToInvite(int count);

  /// Label of the circle-name text field.
  ///
  /// In en, this message translates to:
  /// **'Circle Name'**
  String get nameCircleNameLabel;

  /// Hint inside the circle-name text field showing example names.
  ///
  /// In en, this message translates to:
  /// **'e.g., Family, Close Friends'**
  String get nameCircleNameHint;

  /// Validation error shown when the circle-name field is left empty.
  ///
  /// In en, this message translates to:
  /// **'Please enter a circle name'**
  String get nameCircleNameEmptyError;

  /// Validation error shown when the circle name exceeds 50 characters.
  ///
  /// In en, this message translates to:
  /// **'Name must be 50 characters or less'**
  String get nameCircleNameTooLongError;

  /// Plain-language note explaining what sharing in this circle means. 'Settings → Identity' is a navigation breadcrumb.
  ///
  /// In en, this message translates to:
  /// **'Everyone in this circle can see each other\'s location, and each other\'s public name and photo. Your name and photo are public on the Nostr network, not private to this circle. This circle stays separate from any others you\'re in, so its members can\'t see your other circles or who\'s in them.'**
  String get nameCircleSharingInfo;

  /// Primary button that creates the circle on the naming step.
  ///
  /// In en, this message translates to:
  /// **'Create Circle'**
  String get nameCircleCreateCta;

  /// Progress label shown while the encrypted MLS group is being created.
  ///
  /// In en, this message translates to:
  /// **'Creating secure group...'**
  String get nameCircleStageCreatingGroup;

  /// Progress label shown when circle creation has completed.
  ///
  /// In en, this message translates to:
  /// **'Done!'**
  String get nameCircleStageComplete;

  /// Accessibility live-region label announcing the current circle-creation stage. {stage} is one of the stage labels.
  ///
  /// In en, this message translates to:
  /// **'Creation progress: {stage}'**
  String nameCircleProgressSemantics(String stage);

  /// Accessibility value announcing creation progress as a percentage, e.g. '66 percent complete'.
  ///
  /// In en, this message translates to:
  /// **'{percent} percent complete'**
  String nameCirclePercentComplete(int percent);

  /// Snackbar, and spoken announcement, after creating a circle when not every invitation was sent yet, including when none was. The circle IS created. {sent} is how many invitations a relay accepted, always less than {total}, the number invited. Haven sends the ones no relay has accepted again for up to four days from the invite, while Haven is open and, with the permission below, in the background; after that it stops, and only removing the person and adding them again sends a new one. 'Allowed to restart sharing on its own' is one fixed term, worded the same in every text that uses it: background sharing is on, both location-sharing notices are accepted (the background one in its current version), Haven has the location permission it needs to work while closed ('Allow all the time' on Android 11 or newer, any location access on older Android, 'Always' on iPhone), and on Android neither the user nor Haven itself has stopped Haven's sharing since Haven was last opened, as far as Haven can tell. In the term, 'it' is always Haven. 'Up to four days' is a limit, never a promise that it takes that long. Say 'sent' (a relay accepted it), never 'delivered'. {sent} must not govern inflection: restructure as TRANSLATION_GUIDE.md says. 'They', 'them' and 'someone' are one person of unknown gender. {name} is the user-entered circle name.
  ///
  /// In en, this message translates to:
  /// **'{total, plural, =1{Circle \"{name}\" created. {sent} of 1 invitation sent so far. Haven keeps sending it for up to four days, while Haven is open and in the background when it’s allowed to restart sharing on its own. If they haven’t joined by then, remove them and add them again.} other{Circle \"{name}\" created. {sent} of {total} invitations sent so far. Haven keeps sending the rest for up to four days, while Haven is open and in the background when it’s allowed to restart sharing on its own. If someone hasn’t joined by then, remove them and add them again.}}'**
  String nameCircleCreatedSentSoFarSnack(String name, int sent, int total);

  /// Success snackbar after creating a circle, naming it and how many invitations were sent. {name} is the user-entered circle name.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{Circle \"{name}\" created! 1 invitation sent.} other{Circle \"{name}\" created! {count} invitations sent.}}'**
  String nameCircleCreatedSnack(String name, int count);

  /// Error shown on the naming step when the user's identity could not be used to create the circle.
  ///
  /// In en, this message translates to:
  /// **'Identity error. Please check your identity setup.'**
  String get nameCircleIdentityError;

  /// Error shown on the naming step when circle creation fails.
  ///
  /// In en, this message translates to:
  /// **'Failed to create circle. Please try again.'**
  String get nameCircleCreateError;

  /// Error shown on the naming step when the user already belongs to the maximum number of circles ({limit}, kMaxCirclesPerAccount) so the circle was NOT created. Must state the limit AND the remedy — leaving a circle — because retrying can never succeed; do not translate this as a transient failure or add 'try again'. Mark the ceiling EXPLICITLY in your language ('up to', 'at most', 'only', a restrictive construction, a bounding particle — whatever your language uses): a bare positive ('you can be in 10 circles') reads as capability or permission rather than as a limit in most of the languages this app ships, and under a possessive framing it is also ambiguous between 'exactly 10' and 'up to 10'. Eleven of the twelve locales independently had to add a limiter to the previous, unmarked English wording, which is why the English marks it now too. {limit} is the maximum, currently 10.
  ///
  /// In en, this message translates to:
  /// **'You can be in up to {limit} circles at a time. Leave a circle to make room for a new one.'**
  String nameCircleRosterFullError(int limit);

  /// Error shown on the naming step when creating a circle is refused because every relay Haven can carry a new circle over is one the user's own relay lists name, or named in the past: Haven never puts a circle on a relay that has seen the user's public key, and a relay that once sat on the inbox or key-package list stays excluded even after it is removed, while a profile-list entry counts only while it is listed — so no remedy is reliable enough to promise, and the copy promises none (an earlier draft said 'remove one and try again', which is false for a removed relay). The fixed copy for the core's typed refusal (RefusalFfi.noLocationRelay) — Haven never shows the underlying error. It must read as definitive, never as a transient failure. Never name a relay or say how many.
  ///
  /// In en, this message translates to:
  /// **'Haven can\'t create this circle: every relay it uses for circles is, or once was, on your own relay lists, so none of them can carry it.'**
  String get circleCreateRefusedNoLocationRelay;

  /// Error shown on the naming step when creating a circle with two or more people is refused because the invitation that starts it would be too large to be carried. Haven made nothing and sent nothing. Fewer people usually fit, but not always (one person's invitation alone can be too large), so the advice is a possibility, never a promise; the only advice is the one in the English text. Never claim a circle can never have this many people, and never claim the number of people is the cause. Keep it calm and definitive. Never state a number of people or members, never mention relays or servers, and never say 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'A new circle can’t start with everyone you chose. Nothing was sent, and no circle was created. Starting with fewer people may help.'**
  String get circleCreateRefusedCircleFull;

  /// Error shown on the naming step when creating a circle with exactly one other person is refused because the invitation that starts it would be too large to be carried: this person's invitation is unusually large. Haven made nothing and sent nothing. Nothing the user can change fixes it, so give no advice and never suggest trying again; the only advice is the one in the English text (none). It is nobody's fault: never blame the person. 'This person' is gender-neutral. Never state a number, never mention relays or servers, and never say 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'A new circle can’t start with this person. Nothing was sent, and no circle was created.'**
  String get circleCreateRefusedCircleFullOne;

  /// Title of the add-member page (AppBar), naming the circle members are being added to. {circleName} is the user-chosen circle name.
  ///
  /// In en, this message translates to:
  /// **'Add to {circleName}'**
  String addMemberTitle(String circleName);

  /// Plain-language note on the add-member page explaining what a new member can see once they accept.
  ///
  /// In en, this message translates to:
  /// **'Once they accept, they will see everyone\'s location from that point on, never anything sent before they joined. They will also see the public keys of everyone already in this circle.'**
  String get addMemberInfo;

  /// Member validation error shown when the entered public key is already a member of this circle.
  ///
  /// In en, this message translates to:
  /// **'Already in this circle'**
  String get addMemberAlreadyInCircle;

  /// Label of the send button on the add-member page, pluralised by the number of selected members.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{Send invitation} other{Send invitations}}'**
  String addMemberSendInvitation(int count);

  /// In-progress label of the send button on the add-member page, pluralised by the number of selected members.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{Sending invitation...} other{Sending invitations...}}'**
  String addMemberSendingInvitation(int count);

  /// Success snackbar after fully sending invitations on the add-member page. {circleName} is the circle name.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{Invitation sent to {circleName}} other{Invitations sent to {circleName}}}'**
  String addMemberSentToCircle(int count, String circleName);

  /// Snackbar (and spoken announcement) on the add-member page when not every invitation was sent yet. {sent} is how many a relay accepted, always less than {total}. Haven sends the ones no relay has accepted again for up to four days from the invite, while Haven is open and, with the permission below, in the background; after that it stops, and only removing the person and adding them again sends a new one. 'Allowed to restart sharing on its own' is one fixed term, worded the same in every text that uses it: background sharing is on, both location-sharing notices are accepted (the background one in its current version), Haven has the location permission it needs to work while closed ('Allow all the time' on Android 11 or newer, any location access on older Android, 'Always' on iPhone), and on Android neither the user nor Haven itself has stopped Haven's sharing since Haven was last opened, as far as Haven can tell. In the term, 'it' is always Haven. 'Up to four days' is a limit, never a promise that it takes that long. Say 'sent' (a relay accepted it), never 'delivered'. {sent} must not govern inflection: restructure as TRANSLATION_GUIDE.md says. 'They', 'them' and 'someone' are one person of unknown gender. The shown text isolates {circleName}; the announcement is built from the raw name.
  ///
  /// In en, this message translates to:
  /// **'{total, plural, =1{{sent} of 1 invitation to {circleName} sent so far. Haven keeps sending it for up to four days, while Haven is open and in the background when it’s allowed to restart sharing on its own. If they haven’t joined by then, remove them and add them again.} other{{sent} of {total} invitations to {circleName} sent so far. Haven keeps sending the rest for up to four days, while Haven is open and in the background when it’s allowed to restart sharing on its own. If someone hasn’t joined by then, remove them and add them again.}}'**
  String addMemberSentSoFar(int sent, int total, String circleName);

  /// Snackbar (and spoken announcement) when an added person is on the member list but no invitation is left to send them; only removing and re-adding them helps. The shown text isolates {circleName}; the announcement uses the raw name. 'That person' / 'them' are gender-neutral. Say 'sent' (a relay accepted it), never 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'Haven can’t send the invitation to {circleName}. Remove that person and add them again.'**
  String addMemberReinviteNeeded(String circleName);

  /// Error shown when creating a circle or adding members is refused because an invitee lists no inbox relay an invitation could reach. Nothing was created or sent. The refusal names nobody: never say who, how many, or which app they use; never say 'open Haven'; never imply they did something wrong; never say 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'Haven can’t invite everyone you chose, because it couldn’t find where to send at least one of their invitations. Ask the people you chose to check that their app can receive invitations, then try again.'**
  String get memberCannotReceiveInvitations;

  /// Error snackbar when adding exactly one person to an existing circle is refused because the change that adds them would be too large for the circle's relays to carry. The change was undone and nobody was added; do not say that nothing was sent. The cause can be the circle's size or this person's unusually large key package, so never say the circle is full and never claim it can take nobody else. It is not a failure and not anyone's fault: keep it calm and definitive, give no advice and never suggest trying again. 'This person' is gender-neutral. Never state a number of people or members, never mention relays or servers, and never say 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'This circle has no room for this person, so nobody was added.'**
  String get addMemberCircleFull;

  /// Error snackbar when adding two or more people to an existing circle at once is refused because the one change that adds them all would be too large for the circle's relays to carry. The change was undone and nobody was added; do not say that nothing was sent. Fewer people usually fit, but not always (the circle may have no room for even one more), so the advice is a possibility, never a promise. Never claim the circle can take none of them, and never promise that adding them one by one works. Keep it calm and definitive. Never state a number of people or members, never mention relays or servers, and never say 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'This circle can’t take everyone you chose, so nobody was added. Fewer people may fit.'**
  String get addMemberCircleFullSeveral;

  /// Action button on the snackbar that reports how many invitations were sent so far when some were not yet (nameCircleCreatedSentSoFarSnack). It opens a list of the people whose invitation is still being sent. Keep it short: it sits under the snackbar text.
  ///
  /// In en, this message translates to:
  /// **'Show who'**
  String get missedInvitationsShowWho;

  /// Title of the dialog opened by missedInvitationsShowWho, listing by shortened public key (npub1…) each person whose invitation was not sent. {count} is how many are listed, always at least 1. Say 'sent', never 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{Invitation not sent} other{Invitations not sent}}'**
  String missedInvitationsTitle(int count);

  /// Error snackbar shown when adding a member fails.
  ///
  /// In en, this message translates to:
  /// **'Failed to add member. Please try again.'**
  String get addMemberError;

  /// Title of the QR-code scanner page (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Scan QR Code'**
  String get qrScannerTitle;

  /// Tooltip on the torch/flashlight toggle button in the QR scanner.
  ///
  /// In en, this message translates to:
  /// **'Toggle flash'**
  String get qrScannerToggleFlash;

  /// Tooltip on the front/back camera switch button in the QR scanner.
  ///
  /// In en, this message translates to:
  /// **'Switch camera'**
  String get qrScannerSwitchCamera;

  /// Instruction text overlaid on the QR scanner camera view.
  ///
  /// In en, this message translates to:
  /// **'Position the QR code within the frame'**
  String get qrScannerInstruction;

  /// Status text shown below the QR scanner instruction while scanning.
  ///
  /// In en, this message translates to:
  /// **'Scanning...'**
  String get qrScannerScanning;

  /// Shown in place of the camera view on the QR scanner page when the camera permission is not granted. Shown above an 'Open settings' button (commonOpenSettings) that opens Haven's app settings, where the permission can be allowed.
  ///
  /// In en, this message translates to:
  /// **'Haven needs camera access to scan a QR code. You can allow it in Settings.'**
  String get qrScannerCameraDenied;

  /// Shown in place of the camera view on the QR scanner page when the device has no camera or the camera could not be started (for example, another app is using it).
  ///
  /// In en, this message translates to:
  /// **'The camera isn\'t available right now.'**
  String get qrScannerCameraUnavailable;

  /// Subtitle shown for an accepted member with no cached location.
  ///
  /// In en, this message translates to:
  /// **'No recent location'**
  String get circleMemberNoRecentLocation;

  /// Tooltip on the admin button that removes a member from the circle. LIVE since 2026-08-15: rendered by CircleMemberTile for an admin viewer on another member's row in a circle that is not blocked, and wired from circles_bottom_sheet.dart to CircleService.removeMember through confirmAndRemoveMember. Do NOT confuse this with the sibling pendingMemberRemoveTooltip, which removes an npub from the local pre-invite picker rather than a member from a circle. The button is also rendered DISABLED (same tooltip) on every other row while one removal is in flight.
  ///
  /// In en, this message translates to:
  /// **'Remove from circle'**
  String get circleMemberRemoveTooltip;

  /// Title of the confirmation dialog for the admin removing a member. Names the member so the admin can check they tapped the row they meant.
  ///
  /// In en, this message translates to:
  /// **'Remove {name}?'**
  String circleMemberRemoveDialogTitle(String name);

  /// Body of the remove-member confirmation dialog. States what removal does and does not do: the group re-keys so the removed member cannot read later location updates (INV-E-REMOVAL-ADVANCES-EPOCH), the convergence caveat is the same one leaving carries, already-received locations are beyond our reach, and there is no undo short of a fresh invitation. Do NOT add a claim that the removed person is notified, or that anything already delivered is deleted — neither is true.
  ///
  /// In en, this message translates to:
  /// **'They stop being able to read anything new from this circle once the rest of it has caught up, usually within a few minutes, longer for anyone who was offline at the time. Whatever they already received stays on their phone. To undo this you would have to invite them again.'**
  String get circleMemberRemoveDialogBody;

  /// Destructive confirm button in the remove-member dialog.
  ///
  /// In en, this message translates to:
  /// **'Remove'**
  String get circleMemberRemoveConfirm;

  /// Label of the progress indicator that replaces the remove button on the row being removed, and the screen-reader announcement made once when the removal starts.
  ///
  /// In en, this message translates to:
  /// **'Removing {name}…'**
  String circleMemberRemoveInProgress(String name);

  /// SnackBar and screen-reader announcement after a removal that was published and acknowledged by at least one relay. Past tense is accurate: the service only returns once the commit is confirmed (Security Rule 13).
  ///
  /// In en, this message translates to:
  /// **'Removed {name} from the circle'**
  String circleMemberRemoveSuccess(String name);

  /// SnackBar and screen-reader announcement after a failed removal. 'Nothing changed' is exact rather than reassuring: the service rolls its staged commit back when the publish is not acknowledged, so the member is still in the circle and the epoch did not move.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t remove {name}. Nothing changed — check your connection and try again.'**
  String circleMemberRemoveError(String name);

  /// Screen-reader announcement only (no visual message) when a removal is waiting for a relay to confirm it; meanwhile the circle is held in both directions. {name} is the member's display name, passed raw (never bidi-isolated) because this is speech. Do not say the person was removed.
  ///
  /// In en, this message translates to:
  /// **'Still removing {name}: waiting for the relays. Until it’s done, nothing is shared with this circle.'**
  String circleMemberRemoveAwaitingAnnouncement(String name);

  /// Chip label marking a circle member as an administrator.
  ///
  /// In en, this message translates to:
  /// **'Admin'**
  String get circleMemberAdmin;

  /// Accessibility hint appended to a member's name when no location is available.
  ///
  /// In en, this message translates to:
  /// **'no location available'**
  String get circleMemberHintNoLocation;

  /// Accessibility hint appended to a member's name when the row is a non-actionable member.
  ///
  /// In en, this message translates to:
  /// **'member'**
  String get circleMemberHintMember;

  /// Accessibility hint appended to a member's name when tapping the row centers the map on them.
  ///
  /// In en, this message translates to:
  /// **'tap to center map on their location'**
  String get circleMemberHintTapToCenter;

  /// Tooltip on the button that checks a pending member again: after the lookup failed, found a package that could not be used, or found one from a Haven that needs updating (which updating Haven replaces).
  ///
  /// In en, this message translates to:
  /// **'Retry validation'**
  String get pendingMemberRetryTooltip;

  /// Tooltip on the button that drops someone from the staged list of people you are about to invite, BEFORE any invitation is sent. Deliberately not "Remove member": an admin can remove an existing member from a circle (circleMemberRemoveTooltip, "Remove from circle"), and this label must not be readable as that.
  ///
  /// In en, this message translates to:
  /// **'Remove from list'**
  String get pendingMemberRemoveTooltip;

  /// Accessibility label for the spinner shown while a pending member is being validated.
  ///
  /// In en, this message translates to:
  /// **'Validating'**
  String get pendingMemberValidating;

  /// Accessibility label for the icon shown when a pending member passed validation.
  ///
  /// In en, this message translates to:
  /// **'Valid'**
  String get pendingMemberValid;

  /// Accessibility label for the warning icon on a pending member who failed validation or needs to update Haven; the row's subtitle says which.
  ///
  /// In en, this message translates to:
  /// **'Warning'**
  String get pendingMemberWarning;

  /// Subtitle shown while a pending member's KeyPackage is being fetched.
  ///
  /// In en, this message translates to:
  /// **'Checking availability...'**
  String get pendingMemberCheckingAvailability;

  /// Subtitle shown when a pending member passed validation and can be invited.
  ///
  /// In en, this message translates to:
  /// **'Ready to invite'**
  String get pendingMemberReadyToInvite;

  /// Subtitle shown when a pending member's discovered KeyPackage cannot be used by this Haven version: it comes from an older Haven, or from a Haven that was updated but has not been opened since (an updated Haven replaces its old invitation key once it is opened and its update notice is answered). The person must update Haven, or open it if they already have, before they can be invited.
  ///
  /// In en, this message translates to:
  /// **'Needs to update or open Haven'**
  String get pendingMemberNeedsUpdate;

  /// Shown beside a person the user is trying to invite when the invitation key they published is one Haven cannot use (for example incomplete or malformed). Opening Haven on their phone publishes a new one. Different from pendingMemberNeedsUpdate, which is for someone still on an older Haven.
  ///
  /// In en, this message translates to:
  /// **'Haven can’t invite them right now. Ask them to open Haven, then try again.'**
  String get memberKeyPackageStale;

  /// Hint inside the member-search text field where a person's public key (npub) is entered. Use the same term for 'public key' as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'Enter public key...'**
  String get memberSearchHint;

  /// Tooltip on the button that pastes a public key from the clipboard.
  ///
  /// In en, this message translates to:
  /// **'Paste from clipboard'**
  String get memberSearchPasteTooltip;

  /// Tooltip on the button that adds the entered public key.
  ///
  /// In en, this message translates to:
  /// **'Add member'**
  String get memberSearchAddTooltip;

  /// Tooltip on the button that opens the QR scanner to add a member.
  ///
  /// In en, this message translates to:
  /// **'Scan QR Code'**
  String get memberSearchScanTooltip;

  /// Helper text under the member-search field: the one place the add-members screen says what to ask a person for. 'Public key' is the person's Nostr public key (npub) — use the same term as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'Ask contacts for their public key or QR code'**
  String get memberSearchHelper;

  /// Inline error shown when the entered text is not a recognizable public key (npub). Use the same term for 'public key' as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'No valid public key found'**
  String get memberSearchNoValidId;

  /// Inline error shown when the entered public key is already in the selected list.
  ///
  /// In en, this message translates to:
  /// **'Member already added'**
  String get memberSearchAlreadyAdded;

  /// Heading above the list of people offered as picks when inviting someone to a circle. It states ONLY that each pubkey is on the member list of a circle stored on this device. Haven cannot observe whether any of them ever accepted an invitation — processing an MLS Welcome puts nothing on the wire — so this heading must never say or imply joined, accepted, confirmed, verified, active, connected, or sharing with you.
  ///
  /// In en, this message translates to:
  /// **'Members of your circles'**
  String get memberPickerSectionRoster;

  /// Spoken by screen readers as part of every picker row's label, because a reader swiping row by row never hears the heading above them. Same claim, and the same restrictions, as memberPickerSectionRoster, phrased for one person.
  ///
  /// In en, this message translates to:
  /// **'Member of your circles'**
  String get memberPickerTierRoster;

  /// Shown, and announced once, when what was typed matches nobody in the user's circles. The person can still be invited by pasting their full public key, so this must not read as a dead end.
  ///
  /// In en, this message translates to:
  /// **'No matches in your circles'**
  String get memberPickerNoMatches;

  /// Screen-reader label for the progress indicator shown while the on-device list of co-members is read. No relay is contacted; do not imply a download.
  ///
  /// In en, this message translates to:
  /// **'Loading people from your circles'**
  String get memberPickerLoading;

  /// Shown in place of the picker's list when the on-device directory of co-members could not be read at all (a storage or lookup fault) — distinct from memberPickerNoMatches, which means the read SUCCEEDED and simply matched nobody, and distinct from the silent empty state on a fresh install, which means the read succeeded and truthfully found no co-members yet. This string must never be read as either of those: it says the answer is unknown, not that it is empty or negative. The person can still be invited by pasting or scanning their full public key, so this must not read as a dead end, and must not display any raw error text (Security Rule 8 — never surface exception detail to the UI).
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t load who\'s in your circles right now'**
  String get memberPickerDirectoryUnavailable;

  /// Announced to screen readers once a search has settled, giving how many people match what was typed. Deliberately a label-and-number construction rather than a sentence, so that no language needs a plural form for it.
  ///
  /// In en, this message translates to:
  /// **'Matches: {count}'**
  String memberPickerMatchesAnnouncement(int count);

  /// Why someone cannot be added: the entered public key, or the row, is the user's own. Shown under the search field when the user enters their own public key, and as the reason on a disabled picker row. Must stay distinct from 'Already in this circle' — being unable to invite yourself is a different fact from already being a member. Use the same term for 'public key' as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'This is your own public key'**
  String get memberPickerReasonSelf;

  /// Screen-reader custom action on a picker row that SPEAKS the person's public key aloud — it does not display or open it. The word 'aloud' is load-bearing: without it, four of the first five translators rendered 'read' in the read-with-your-eyes sense, which many languages distinguish with a different verb entirely (German vorlesen vs lesen). Translate the speaking sense. This label is also a fixed string and must never contain the key itself: Flutter interns custom-action labels in a process-wide map with no prune path, so a per-person label would hold identifier text for the life of the process.
  ///
  /// In en, this message translates to:
  /// **'Read public key aloud'**
  String get memberPickerReadPublicKey;

  /// Heading above the SECOND section of the invite picker (below memberPickerSectionRoster): people who shared a circle with the user within the last few days but are no longer on any current circle's member list (P3, plan §7.2). States ONLY roster provenance, exactly like memberPickerSectionRoster — Haven cannot observe whether any of them ever accepted an invitation or is still reachable, so this heading must never say or imply joined, accepted, confirmed, verified, active, connected, or sharing with you.
  ///
  /// In en, this message translates to:
  /// **'Recently in your circles'**
  String get memberPickerSectionRecent;

  /// Spoken by screen readers as part of every tier-1 (recent) picker row's label, because a reader swiping row by row never hears the heading above them. Same claim, and the same restrictions, as memberPickerSectionRecent, phrased so it also reads naturally appended to one person's name.
  ///
  /// In en, this message translates to:
  /// **'Recently in your circles'**
  String get memberPickerTierRecent;

  /// Tooltip shown on long-press on the small mark beside a picker row's name when the name shown is the local nickname the user saved for that person, rather than their public Nostr name. On THIS surface the mark carries no semantics label of its own — its enclosing Semantics node drops every descendant, so a screen reader hears this string only as ONE CLAUSE inside the row's own joined label, spoken together with the person's name and tier, never as its own announcement the way a standalone icon label would be. Translate it so it reads naturally appended after a name in a list of short clauses, not as a self-contained sentence. States where the name came from and nothing more — it is NOT a verification, trust, safety or identity-confirmation claim, and must not be translated as one. Same string and purpose as invitationCardNicknameNote on the invitation card, where the mark DOES carry its own semantics label as a separate node — the wording is shared between the two screens, but only invitationCardNicknameNote is spoken that way.
  ///
  /// In en, this message translates to:
  /// **'Your nickname for them, not their public name'**
  String get memberPickerNicknameNote;

  /// Shown on an invite-picker row, and included in its screen-reader label, ONLY when another row in the FIRST section (memberPickerSectionRoster, tier-0) resolves to the exact same displayed name as this one. It can never appear in the recent section: a tier-1 person is no longer a co-member of anything, so no current circle could be the reason their name collides. {circleName} is chosen to be UNIQUE to this row among every row it collides with — the alphabetically first of THIS row's own circles that is NOT also a circle any OTHER colliding row's person shares with the user, so the two colliding rows normally name DIFFERENT circles. When no such circle exists (every one of this row's circles is also shared by a rival), this note is omitted for that row entirely rather than repeating a name a colliding row already shows. It is emphatically NOT a circle the two colliding people share with each other (such a circle could not tell them apart); never translate it as a shared, common or mutual circle. Translate as a label-and-value construction, exactly like memberPickerMatchesAnnouncement: the circle noun in its plain citation form, a colon, then the name. NEVER render it as a prepositional or locative phrase — on real circle names 'In {circleName}' collides with ordinary locative idiom ('In Family', 'In Brooklyn', and the per-locale equivalents of the very names nameCircleNameHint itself suggests), which in a location-sharing app announces a place the person is not. The label-value shape also avoids case government and possessive re-readings, and it needs no quotation marks, which screen readers do not speak at default verbosity. This is the ONE exception to the rule that Haven never names a circle on this screen (plan §7.2); do not reuse this copy, or invent similar copy, anywhere else the picker shows a person. {circleName} is a name the user (or someone in the circle) chose locally.
  ///
  /// In en, this message translates to:
  /// **'Circle: {circleName}'**
  String memberPickerCollisionCircleLabel(String circleName);

  /// Shown, and spoken by a screen reader as part of the row's label, on the typed-npub row of the invite picker while the lookup of that person's published profile is still in flight. Also announced once on its own when the row appears with the lookup still running, so it must read as a complete status. A short status, not a sentence about relays. Ends with an ellipsis character to mark an activity in progress.
  ///
  /// In en, this message translates to:
  /// **'Looking up published profile…'**
  String get memberPickerStrangerLookingUp;

  /// Shown, and spoken by a screen reader, on the typed-npub row of the invite picker when the lookup finished without a name to show — because the person has published none, or because no relay answered. It must NOT say or imply that the person, the key or the account does not exist, is invalid or is wrong: the key is valid and the person can still be added. It is also announced once on its own when the lookup settles, so it must read as a complete statement.
  ///
  /// In en, this message translates to:
  /// **'No published name found'**
  String get memberPickerStrangerNotFound;

  /// Announced to screen readers ONCE when the lookup for a typed npub finds a published name. {name} is the name the PERSON chose and published themselves — remote-authored text, not verified by Haven. Translate as a label-and-value construction, exactly like memberPickerMatchesAnnouncement: the noun phrase for a name someone has published, a colon, then the name. Never use a word meaning 'verified', 'confirmed' or 'real name'.
  ///
  /// In en, this message translates to:
  /// **'Published name: {name}'**
  String memberPickerStrangerFoundAnnouncement(String name);

  /// Indicator shown after the visible member chips for the remaining members, e.g. '+2 more'.
  ///
  /// In en, this message translates to:
  /// **'+{count} more'**
  String selectedMembersMore(int count);

  /// Heading of a pending circle invitation card, and the largest text on it. Deliberately NOT the circle's name: pre-join the name is still inside the encrypted Welcome, so the card can only say what the item IS. Must not name, number or otherwise imply a specific circle.
  ///
  /// In en, this message translates to:
  /// **'Circle invitation'**
  String get invitationCardHeading;

  /// Accessibility label summarizing an invitation card. {inviter} is the inviter's local nickname if the user saved one, else their resolved public name, else their shortened npub. 'a circle' is indefinite on purpose — see invitationCardHeading; do not reintroduce a circle name or a member count, neither of which Haven knows before the invitation is accepted. 'sent by', NOT 'invited by': the participle in 'invited by' agrees with the READER, whose gender Haven never asks for — five translators independently hit this and each replaced it with a send-verb attached to the invitation. Keep {inviter} LAST: it usually resolves to a ~21-character npub, and a screen-reader listener needs the gist before the key.
  ///
  /// In en, this message translates to:
  /// **'Invitation to join a circle, sent by {inviter}'**
  String invitationCardSemantics(String inviter);

  /// Accessibility label for the inviter row of an invitation card. {inviter} is the inviter's shortened npub; the label says what that string is — their public key — rather than reading it out as a name. Use the same term for 'public key' as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'Invited by public key {inviter}'**
  String invitationCardInvitedBySemantics(String inviter);

  /// Visible inviter line on an invitation card. {inviter} is the nickname the user saved for the inviter when there is one, else the inviter's resolved public name, else their shortened npub; the npub is then shown on its own line beneath.
  ///
  /// In en, this message translates to:
  /// **'Invited by: {inviter}'**
  String invitationCardInvitedBy(String inviter);

  /// Tooltip and screen-reader label on the small mark beside the inviter line when the name shown is the nickname the user saved on this device rather than the inviter's public Nostr name. States where the name came from and nothing more: it is NOT a verification, trust, safety or identity-confirmation claim, and must not be translated as one.
  ///
  /// In en, this message translates to:
  /// **'Your nickname for them, not their public name'**
  String get invitationCardNicknameNote;

  /// Relative time shown on an invitation card when it arrived moments ago.
  ///
  /// In en, this message translates to:
  /// **'Just now'**
  String get invitationCardJustNow;

  /// Relative time shown on an invitation card, in days. The 'd' abbreviation is compact and intentionally English.
  ///
  /// In en, this message translates to:
  /// **'{count}d ago'**
  String invitationCardDaysAgo(int count);

  /// Relative time shown on an invitation card, in hours. The 'h' abbreviation is compact and intentionally English.
  ///
  /// In en, this message translates to:
  /// **'{count}h ago'**
  String invitationCardHoursAgo(int count);

  /// Relative time shown on an invitation card, in minutes. The 'm' abbreviation is compact and intentionally English.
  ///
  /// In en, this message translates to:
  /// **'{count}m ago'**
  String invitationCardMinutesAgo(int count);

  /// Button that declines a circle invitation.
  ///
  /// In en, this message translates to:
  /// **'Decline'**
  String get invitationCardDecline;

  /// Button that accepts a circle invitation.
  ///
  /// In en, this message translates to:
  /// **'Accept'**
  String get invitationCardAccept;

  /// Snackbar confirming a circle invitation was accepted.
  ///
  /// In en, this message translates to:
  /// **'Invitation accepted'**
  String get invitationAcceptedSnack;

  /// Snackbar confirming a circle invitation was declined.
  ///
  /// In en, this message translates to:
  /// **'Invitation declined'**
  String get invitationDeclinedSnack;

  /// Error snackbar shown when accepting an invitation fails.
  ///
  /// In en, this message translates to:
  /// **'Failed to accept invitation. Please try again.'**
  String get invitationAcceptError;

  /// Shown on an invitation card when the invitation can never be accepted on this phone (it was made for keys this phone no longer holds, for example after Haven's encryption-engine upgrade; or what it carries was not written by the inviter it shows, or it is for a circle this phone is leaving); the card is then removed. Must not name a cause: the one remedy for every case is a new invitation from the person named. {name} is the inviter's nickname, else their public name, else their shortened npub. Keep the inviter gender-neutral.
  ///
  /// In en, this message translates to:
  /// **'This invitation can no longer be used. Ask {name} to invite you again. They may need to update Haven first.'**
  String invitationNeedsNewInviteError(String name);

  /// Title of the dialog shown when accepting an invitation would replace a circle already on this phone (the user was removed from it without this phone seeing it). Asks for the user's explicit consent; the default (focused) action is commonCancel, which changes nothing.
  ///
  /// In en, this message translates to:
  /// **'Join this circle again?'**
  String get rejoinDialogTitle;

  /// Body of the rejoin dialog (rejoinDialogTitle). {inviterName} is the inviter's nickname, else their public name, as on the invitation card; keep them gender-neutral. {circleName} is this phone's own name for the circle. 'Replaces this phone's copy' is the honest consequence. 'Decline' and 'Cancel' must be the exact translations of invitationCardDecline and commonCancel (the dialog's buttons): Decline is final, Cancel keeps the invitation. Must not promise anything about other members.
  ///
  /// In en, this message translates to:
  /// **'{inviterName} invited you to “{circleName}”, which is already on this phone. This can happen if you were removed from it and invited back. Joining again replaces this phone’s copy of the circle. Decline ends this invitation for good; Cancel keeps it for later.'**
  String rejoinDialogBody(String inviterName, String circleName);

  /// Body of the rejoin dialog when the inviter has no name to show (the invitation card above shows their key). {circleName} is this phone's name for the circle. 'Decline' and 'Cancel' must be the exact translations of invitationCardDecline and commonCancel (the dialog's buttons). Decline is final; Cancel keeps the invitation.
  ///
  /// In en, this message translates to:
  /// **'You were invited to “{circleName}”, which is already on this phone. This can happen if you were removed from it and invited back. Joining again replaces this phone’s copy of the circle. Decline ends this invitation for good; Cancel keeps it for later.'**
  String rejoinDialogBodyUnnamed(String circleName);

  /// Rejoin dialog button that gives the consent: joins the circle again from the invitation. The dialog's other buttons are commonCancel (keeps the invitation, changes nothing) and invitationCardDecline (declines the invitation).
  ///
  /// In en, this message translates to:
  /// **'Join again'**
  String get rejoinDialogConfirm;

  /// Error snackbar shown when the user already belongs to the maximum number of circles ({limit}, kMaxCirclesPerAccount) so the invitation was NOT accepted. Must state the limit AND the remedy — leaving a circle — and must keep the reassurance that the invitation is still waiting; do not translate this as a transient failure or add 'try again'. Mark the ceiling EXPLICITLY in your language ('up to', 'at most', 'only', a restrictive construction, a bounding particle — whatever your language uses): a bare positive ('you can be in 10 circles') reads as capability or permission rather than as a limit in most of the languages this app ships, and under a possessive framing it is also ambiguous between 'exactly 10' and 'up to 10'. Eleven of the twelve locales independently had to add a limiter to the previous, unmarked English wording, which is why the English marks it now too. {limit} is the maximum, currently 10.
  ///
  /// In en, this message translates to:
  /// **'You can be in up to {limit} circles at a time. Leave a circle, then accept this invitation.'**
  String invitationRosterFullError(int limit);

  /// Error snackbar when the user accepts an invitation back into a circle this phone still holds, while a change this phone made to that circle has no relay's confirmation. The change may be one the user asked for or one Haven made by itself, so say 'this phone', never 'you'. The invitation stays in the list, and nothing joins the circle until the user accepts it again: keep that it is the user who accepts, not Haven. 'Later' names no time: do not say 'soon' or 'in a moment', the confirmation may never come.
  ///
  /// In en, this message translates to:
  /// **'This invitation can’t be accepted yet. A change this phone made to the circle is still waiting for a relay to confirm it. Your invitation is kept. You can accept it later.'**
  String get invitationOwnChangeUnresolvedError;

  /// Error snackbar shown when declining an invitation fails.
  ///
  /// In en, this message translates to:
  /// **'Failed to decline invitation. Please try again.'**
  String get invitationDeclineError;

  /// Accessibility label for the expandable circle-selector control.
  ///
  /// In en, this message translates to:
  /// **'Circle selector'**
  String get circleSelectorLabel;

  /// Placeholder shown in the circle selector when no circle is selected.
  ///
  /// In en, this message translates to:
  /// **'Select a circle'**
  String get circleSelectorPlaceholder;

  /// Action at the bottom of the circle-selector dropdown that starts creating a new circle.
  ///
  /// In en, this message translates to:
  /// **'New Circle'**
  String get circleSelectorNewCircle;

  /// Error shown in the circle selector when the circle list fails to load.
  ///
  /// In en, this message translates to:
  /// **'Failed to load circles'**
  String get circleSelectorLoadError;

  /// Shown in the circle selector just after the app starts, while the list of circles is still being opened. It appears under each circle name already known from the last time the app ran (such a row cannot be chosen yet), and in place of the selected circle's name when that is not known yet. A screen reader reads it right after the circle's name. Keep it short; it must not say that there are no circles or that something failed.
  ///
  /// In en, this message translates to:
  /// **'Still loading…'**
  String get circleSelectorStillLoading;

  /// Accessibility announcement when the circle-selector dropdown opens.
  ///
  /// In en, this message translates to:
  /// **'Circle list expanded'**
  String get circleSelectorExpandedAnnouncement;

  /// Accessibility announcement when the circle-selector dropdown closes.
  ///
  /// In en, this message translates to:
  /// **'Circle list collapsed'**
  String get circleSelectorCollapsedAnnouncement;

  /// Tooltip on the info button that opens the circle-details sheet.
  ///
  /// In en, this message translates to:
  /// **'Circle details'**
  String get circleDetailsButtonTooltip;

  /// Title of the circle-details bottom sheet.
  ///
  /// In en, this message translates to:
  /// **'Circle details'**
  String get circleDetailsTitle;

  /// Subtitle of the circle-details sheet, combining the member count with the circle's current encryption epoch, e.g. '3 members · epoch 14'. Deliberately understated: most users never need it, but members comparing two devices use it to tell whether their circles are in sync. 'epoch' is the cryptographic protocol term for the period between two key changes — use the established technical term in your language rather than a literal word for 'era', and keep it lowercase if your language allows. The separator can be changed to whatever punctuation reads naturally.
  ///
  /// In en, this message translates to:
  /// **'{members} · epoch {epoch}'**
  String circleDetailsMembersWithEpoch(String members, int epoch);

  /// Appends the relay-expiry window to the circle-details subtitle, e.g. '3 members · epoch 14 · expiry 4 min'. {meta} is the already-composed member count (with the epoch, when there is one) and must be inserted untouched; {expiry} is the compact duration (circleDetailsExpiryMinutesShort / circleDetailsExpirySecondsShort). Space is the whole point of this segment: for almost every circle it reads '4 min' forever, so it must stay a couple of words on the dimmest line, never a row or a label of its own. 'expiry' is the relay-expiry window of the location message. Do NOT translate it as a promise that messages are deleted, and do NOT make it read as though the CIRCLE expires; what expires is the location message. Reorder freely (a language that wants the duration first can write '{expiry} ... {meta}') and change the separator to whatever punctuation reads naturally, but keep it short enough to sit on one dim line.
  ///
  /// In en, this message translates to:
  /// **'{meta} · expiry {expiry}'**
  String circleDetailsMetaWithExpiry(String meta, String expiry);

  /// Compact minutes duration for the circle-details expiry segment, e.g. '4 min'. Glanceable abbreviation, not prose: it shares one dim line with the member count and the epoch, so keep it to a number plus a short unit and never spell 'minutes' out here (circleDetailsExpiryMinutesLong is the spoken form). The plural branches exist because some languages inflect even the abbreviation; if yours does not, both branches are legitimately identical.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{{count} min} other{{count} min}}'**
  String circleDetailsExpiryMinutesShort(int count);

  /// Compact seconds duration for the circle-details expiry segment, e.g. '30 sec'. Only ever shown for a circle created by another Marmot client that declared a window under a minute — the case where relays drop this phone's location almost immediately — so it must read as alarmingly short next to the usual '4 min', not be rounded away. Same length constraint as circleDetailsExpiryMinutesShort.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{{count} sec} other{{count} sec}}'**
  String circleDetailsExpirySecondsShort(int count);

  /// Spelled-out minutes duration read by screen readers inside circleDetailsExpirySemantics, e.g. 'about 4 minutes'. Never displayed. 'about' is required and must survive translation: the number is rounded to the nearest minute (Haven's own window is 228 seconds, which is what makes the usual reading 'about 4 minutes'). Spell the unit out in full — an abbreviation is what this key exists to avoid. These are consumed at exactly ONE call site, inside circleDetailsExpirySemantics, so a language whose carrier sentence governs the duration may fold the preposition or case into this string rather than leave it stranded (ru does: it carries 'через' and the accusative, and its semantics string has no preposition). Do not 'restore' the English shape there.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{about {count} minute} other{about {count} minutes}}'**
  String circleDetailsExpiryMinutesLong(int count);

  /// Spelled-out seconds duration read by screen readers inside circleDetailsExpirySemantics, e.g. '30 seconds'. Never displayed. Deliberately has no 'about' — unlike the minutes form this number is exact, and hedging an exact figure would be less accurate, not more. Spell the unit out in full. These are consumed at exactly ONE call site, inside circleDetailsExpirySemantics, so a language whose carrier sentence governs the duration may fold the preposition or case into this string rather than leave it stranded (ru does: it carries 'через' and the accusative, and its semantics string has no preposition). Do not 'restore' the English shape there.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{{count} second} other{{count} seconds}}'**
  String circleDetailsExpirySecondsLong(int count);

  /// The whole circle-details subtitle as a screen reader hears it, replacing the terse visible line. {meta} is the visible member count (with the epoch, when there is one), read as-is; {expiry} is the spelled-out duration (circleDetailsExpiryMinutesLong / circleDetailsExpirySecondsLong). Two things are load-bearing and must survive translation. First, 'asks relays to drop' — the expiry is an advisory NIP-40 hint a relay may ignore, so never phrase it as a guarantee that anything is deleted. Second, 'the location updates you send' — this window governs THIS phone's own messages; Haven cannot state what another member's client stamps, so never generalise it to 'this circle's messages' or 'everyone's location'. Third, the duration must unambiguously modify the DROPPING, not the sending. English fences it in preverbal position with commas because a trailing 'after about 4 minutes' otherwise attaches to 'you send' by Late Closure, and a listener gets one pass to recover from that. Do NOT clone the comma fence: independent per-language review found the same ambiguity real in es/fr/pt/ru/ar and structurally impossible in de/tr/hi/ur/ja/ne, where a prenominal relative clause or a comma-closed one already forecloses it — there, mirroring English word order REINTRODUCES the defect. Make the attachment unambiguous by whatever device the language actually uses. Keep it one spoken sentence after {meta}.
  ///
  /// In en, this message translates to:
  /// **'{meta}. Haven asks relays to drop, after {expiry}, the location updates you send to this circle.'**
  String circleDetailsExpirySemantics(String meta, String expiry);

  /// Heading above the list of relays in the circle-details sheet.
  ///
  /// In en, this message translates to:
  /// **'Relays for this circle'**
  String get circleDetailsRelaysHeading;

  /// Placeholder shown in the circle-details sheet when the circle has no recorded relays.
  ///
  /// In en, this message translates to:
  /// **'(none recorded)'**
  String get circleDetailsNoRelays;

  /// Explanatory note under the relay list in the circle-details sheet. Factually load-bearing, and wrong twice before. It renders for EVERY circle: ones older Haven versions created (their relays were the invited members' inbox relays), ones joined from another app's invitation (the relays that app chose), and new ones (up to three relays Haven picks from its own pool). The circle carries no record of which, so the note must stay true for all three: it names no derivation and attributes the choice to no one. Do not reintroduce 'from the invited members' lists', 'copied from your inbox relays', 'chosen at random' or 'never your profile' — each is false for some of those circles. 'cannot be changed in Haven yet' and 'edits to your relay list do not affect them' hold for every circle: a circle's relays are part of its own encrypted state, which no screen in Haven edits, and the user's own relay lists never feed them. LENGTH IS A CORRECTNESS CONSTRAINT HERE, not a style preference: this renders in the circle-details bottom sheet, which is content-sized, and once the body scrolls the sheet's drag-to-dismiss gesture scrolls instead of dismissing. A longer draft of this string broke both `circle_details_layout_test.dart` cases at normal text scale. Keep every fact and keep it tight; a translation must not be longer than the one it replaces, and the normal-scale case of that test, which sweeps every shipped locale, fails when one makes the sheet scrollable.
  ///
  /// In en, this message translates to:
  /// **'This circle\'s encrypted updates travel over these relays. They were set when the circle was created and cannot be changed in Haven yet; edits to your relay list do not affect them.'**
  String get circleDetailsRelaysNote;

  /// Button in the circle-details sheet that opens the add-member page.
  ///
  /// In en, this message translates to:
  /// **'Add member'**
  String get circleDetailsAddMember;

  /// Button in the circle-details sheet that starts leaving the circle.
  ///
  /// In en, this message translates to:
  /// **'Leave Circle'**
  String get circleDetailsLeaveCircle;

  /// Label of the disabled Leave button in Circle details while Haven finishes leaving the circle (sharingHealthTitleLeaving).
  ///
  /// In en, this message translates to:
  /// **'Leaving circle…'**
  String get circleDetailsLeavingInProgress;

  /// Title of the confirmation dialog shown before leaving a circle.
  ///
  /// In en, this message translates to:
  /// **'Leave Circle'**
  String get leaveCircleDialogTitle;

  /// Body of the confirmation dialog shown before leaving a circle.
  ///
  /// In en, this message translates to:
  /// **'Leave this circle? You will stop sending your location to its members and stop seeing theirs. The last position you sent stays on their phones for up to a day. You cannot undo this: you would need a new invitation to rejoin.'**
  String get leaveCircleDialogBody;

  /// Body of the leave dialog for a circle an admin ended, instead of leaveCircleDialogBody. Leaving only removes it from this phone; nothing is sent. 'Leaving' must match leaveCircleConfirm / circleDetailsLeaveCircle.
  ///
  /// In en, this message translates to:
  /// **'This circle has ended, so nothing is shared with it any more. Leaving removes it from this phone.'**
  String get leaveDisbandedCircleDialogBody;

  /// Body of the leave dialog, instead of leaveCircleDialogBody, for a circle the person using this phone was removed from (see sharingHealthTitleRemoved). True because leaving it only removes it from this phone: nothing is sent and no one is told. Must not say or hint who removed them, and must not promise they can rejoin. 'Leaving' must match leaveCircleConfirm / circleDetailsLeaveCircle. Gender-neutral address.
  ///
  /// In en, this message translates to:
  /// **'You’re no longer in this circle, so nothing is shared with it. Leaving removes it from this phone.'**
  String get leaveRemovedCircleDialogBody;

  /// Second paragraph of the leave dialog for an admin of a circle with at least one other member. Say 'tries': after about a day the leave completes even if the hand-over did not reach the relays. 'Admin' must match circleMemberAdmin.
  ///
  /// In en, this message translates to:
  /// **'You’re an admin of this circle. Before you leave, Haven tries to make another member an admin so the circle can keep working.'**
  String get leaveCircleDialogAdminNote;

  /// Confirm button in the leave-circle dialog.
  ///
  /// In en, this message translates to:
  /// **'Leave'**
  String get leaveCircleConfirm;

  /// Internal error message used when the user's identity is unavailable while leaving a circle.
  ///
  /// In en, this message translates to:
  /// **'Identity unavailable'**
  String get leaveCircleIdentityUnavailable;

  /// Snackbar confirming the user left the circle.
  ///
  /// In en, this message translates to:
  /// **'Left circle successfully'**
  String get leaveCircleSuccess;

  /// Error snackbar shown when leaving a circle fails.
  ///
  /// In en, this message translates to:
  /// **'Failed to leave circle'**
  String get leaveCircleError;

  /// Button that starts creating a new circle, pre-filled with the old circle's name. Shown in the sharing status card in Circle details for a circle that stopped working on this phone (sharingHealthTitleUnrecoverable).
  ///
  /// In en, this message translates to:
  /// **'Re-create Circle'**
  String get legacyCircleRecreateCta;

  /// Title of the one-time notice shown on the first launch after Haven's encryption-engine upgrade reset this phone's local Haven data. Shown once per reset, never on a fresh install.
  ///
  /// In en, this message translates to:
  /// **'Haven has been updated'**
  String get storageResetTitle;

  /// What the reset did NOT touch: the user's identity, and the public profile already published to the network. Do not extend this to profile edits that had not finished saving: those were removed (see storageResetLost).
  ///
  /// In en, this message translates to:
  /// **'Your identity is unchanged, and the public profile you already published stays as it is.'**
  String get storageResetKept;

  /// What the reset removed from this phone: the circles made before this update (those who had some re-create each circle and invite its members again), the nicknames the user gave people before this update, and any profile edit that had not finished saving by then (by the time of the update). Scope every removal to the update — 'circles made before this update', 'nicknames … before this update', 'by then' — never 'any circles you had', 'all your circles', bare 'your nicknames' or an unscoped 'profile change': the notice can show again later, after the user has made new circles, given new nicknames and edited their profile, none of which the reset touched. State it as done, not as 'may have been removed'.
  ///
  /// In en, this message translates to:
  /// **'To move to Haven’s new encryption engine, circles made before this update were removed. Re-create them and invite their members again. Nicknames you gave people before this update, and any profile change that had not finished saving by then, were also removed.'**
  String get storageResetLost;

  /// The reset of the relay settings, told as an event of this update, then a promise the app keeps. Never state the relay settings' current state ('your relay settings are Haven's defaults'): the notice can show again after the user has added relays, which the reset did not touch. The second sentence's scope is exact: the user's relay settings (their relay lists) are not published until they press the Continue button (storageResetContinue) or come back from the Relay settings page (storageResetOpenRelaySettings) — returning from that page counts as continuing. Do NOT widen it to 'nothing is published': their profile, invitations and location still go out. Keep both actions recognisably tied to those buttons. There is no setting that stops Haven publishing relay lists; do not imply one.
  ///
  /// In en, this message translates to:
  /// **'This update reset your relay settings to Haven’s defaults. These settings won’t be published until you continue or come back from Relay settings, so you can add your own relays first.'**
  String get storageResetRelays;

  /// Primary button of the storage-reset notice. Dismisses it; only after this (or after returning from Relay settings) may Haven publish the user's relay lists.
  ///
  /// In en, this message translates to:
  /// **'Continue'**
  String get storageResetContinue;

  /// Secondary button of the storage-reset notice. Opens the Relay settings page so the user can add or change relays before their relay lists are published; returning from that page counts as continuing, exactly like the Continue button.
  ///
  /// In en, this message translates to:
  /// **'Relay settings'**
  String get storageResetOpenRelaySettings;

  /// Snackbar when the user answered the storage-reset notice but Haven could not record the answer. The middle sentence is a promise the code keeps, so keep it exact: until the answer is saved Haven publishes neither the user's relay settings (their relay lists) nor their invitation key (the key others need to invite them), and without those nobody can invite them. Do NOT widen it to 'nothing is published': the profile, invitations the user sends and their location still go out. 'Invitation key' is the user-facing name for that key — say it the way you would for something people use to invite you, not a technical term. The snackbar carries a Try Again button (commonTryAgain) that tries to save the answer again; left alone, the notice shows again the next time Haven opens. Must not blame the user or name a technical cause.
  ///
  /// In en, this message translates to:
  /// **'Haven couldn’t save your answer. Until it’s saved, Haven won’t publish your relay settings or invitation key, so no one can invite you yet. Try again, or Haven will ask again the next time it opens.'**
  String get storageResetAcknowledgeFailed;

  /// Accessibility announcement when the circles bottom sheet snaps to its collapsed position.
  ///
  /// In en, this message translates to:
  /// **'Circles panel collapsed'**
  String get circlesPanelCollapsedAnnouncement;

  /// Accessibility announcement when the circles bottom sheet snaps to its fully expanded position.
  ///
  /// In en, this message translates to:
  /// **'Circles panel expanded'**
  String get circlesPanelExpandedAnnouncement;

  /// Accessibility announcement when the circles bottom sheet snaps to its low 'peek' position.
  ///
  /// In en, this message translates to:
  /// **'Circles panel slightly open'**
  String get circlesPanelSlightlyOpenAnnouncement;

  /// Accessibility announcement when the circles bottom sheet snaps to its half-open position.
  ///
  /// In en, this message translates to:
  /// **'Circles panel half open'**
  String get circlesPanelHalfOpenAnnouncement;

  /// Fallback name spoken in the map-recenter accessibility announcement when the tapped member is the current user and has no display name.
  ///
  /// In en, this message translates to:
  /// **'you'**
  String get circleMemberAnnouncementSelf;

  /// Fallback name spoken in the map-recenter accessibility announcement when a tapped member has no display name.
  ///
  /// In en, this message translates to:
  /// **'member'**
  String get circleMemberAnnouncementFallback;

  /// Tooltip on the app-bar button that re-checks the inbox relays for new invitations.
  ///
  /// In en, this message translates to:
  /// **'Refresh invitations'**
  String get invitationsRefreshTooltip;

  /// Message shown on the Invitations page when the pending-invitations list fails to load.
  ///
  /// In en, this message translates to:
  /// **'Could not load invitations'**
  String get invitationsLoadError;

  /// Notice above the Invitations list after a refresh in which at least one of the user's inbox relays refused to let Haven read the user's invitations (it answered, but would not hand them over). {count} is how many refused, at least 1. Stay neutral about why: never say the relay is broken, never mention signing in or passwords. 'Relay settings' names the button under this notice (invitationsNoticeOpenRelaySettings); keep the two in the same words.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{1 inbox relay didn\'t let Haven read your invitations, so an invitation sent only there won\'t reach you. In Relay settings, remove it or add another relay.} other{{count} inbox relays didn\'t let Haven read your invitations, so an invitation sent only there won\'t reach you. In Relay settings, remove them or add another relay.}}'**
  String invitationsNoticeRefused(int count);

  /// Notice above the Invitations list after a refresh in which an invitation was received and opened but could not be stored on this phone, so it is not listed. A 'Try Again' button follows (commonTryAgain), which fetches it again. {count} is how many, at least 1.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{An invitation arrived but couldn\'t be saved on this device.} other{{count} invitations arrived but couldn\'t be saved on this device.}}'**
  String invitationsNoticeNotSaved(int count);

  /// Notice above the Invitations list after a refresh in which none of the user's inbox relays could be reached (no connection, or every relay down). A 'Try Again' button follows (commonTryAgain).
  ///
  /// In en, this message translates to:
  /// **'Haven couldn\'t reach your inbox relays, so new invitations can\'t show up yet.'**
  String get invitationsNoticeOffline;

  /// Notice above the Invitations list after a refresh in which at least one inbox relay was not read in full — it did not finish, or could not be reached while others could. A 'Relay settings' button follows (invitationsNoticeOpenRelaySettings). 'may' is deliberate: nothing shows that an invitation is missing.
  ///
  /// In en, this message translates to:
  /// **'Haven couldn\'t finish checking all your inbox relays, so some invitations may not show up yet.'**
  String get invitationsNoticeIncomplete;

  /// Button under an Invitations notice that opens the relay settings page, where the user can remove an inbox relay or add another. Same words as storageResetOpenRelaySettings, the other button that opens that page.
  ///
  /// In en, this message translates to:
  /// **'Relay settings'**
  String get invitationsNoticeOpenRelaySettings;

  /// Title of the empty state on the Invitations page when there are no pending invitations.
  ///
  /// In en, this message translates to:
  /// **'No Invitations'**
  String get invitationsEmptyTitle;

  /// Message of the empty state on the Invitations page when there are no pending invitations.
  ///
  /// In en, this message translates to:
  /// **'When someone invites you to a circle, it will appear here.'**
  String get invitationsEmptyMessage;

  /// Accessibility label on the app-bar refresh ring when no inbox relay is configured. Tapping opens the relay settings page, so the label states that destination.
  ///
  /// In en, this message translates to:
  /// **'No inbox configured, opens relay settings'**
  String get refreshRingSemanticNoInbox;

  /// Accessibility label on the refresh ring while relays are being checked, e.g. '2 of 3 relays checked'. Read on focus; not announced live.
  ///
  /// In en, this message translates to:
  /// **'{total, plural, =1{{checked} of 1 relay checked} other{{checked} of {total} relays checked}}'**
  String refreshRingSemanticChecking(int checked, int total);

  /// Accessibility label on the Invitations refresh ring when every inbox relay let Haven read the user's invitations and sent all of them ('checked' = read in full). Never say 'responded': a relay that answered but refused the read or did not finish is NOT checked.
  ///
  /// In en, this message translates to:
  /// **'{total, plural, =1{Invitations checked on the relay} other{Invitations checked on all {total} relays}}'**
  String refreshRingSemanticInboxAll(int total);

  /// Accessibility label on the Invitations refresh ring when no inbox relay could be read in full: each refused the read, did not finish, or could not be reached. Do not say 'could not be reached': some may have been reached and refused.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t check invitations on any relay'**
  String get refreshRingSemanticInboxNone;

  /// Accessibility label on the Invitations refresh ring when only some inbox relays were read in full, e.g. 'Invitations checked on 2 of 3 relays'. A partial result always has at least two relays, so no singular form is needed for {total}; {ok} must not govern inflection.
  ///
  /// In en, this message translates to:
  /// **'Invitations checked on {ok} of {total} relays'**
  String refreshRingSemanticInboxPartial(int ok, int total);

  /// Screen-reader announcement when a relay refresh starts (sent via SemanticsService, not a live region).
  ///
  /// In en, this message translates to:
  /// **'Checking relays'**
  String get refreshRingAnnouncementChecking;

  /// Screen-reader announcement at the end of an Invitations refresh when every inbox relay was read in full ('checked' = Haven read all of the user's invitations there). Never say 'responded'.
  ///
  /// In en, this message translates to:
  /// **'Invitations checked on every relay'**
  String get refreshRingAnnouncementInboxAll;

  /// Screen-reader announcement at the end of an Invitations refresh when only some inbox relays were read in full, e.g. 'Invitations checked on 2 of 3 relays'. A partial result always has at least two relays, so no singular form is needed for {total}; {ok} must not govern inflection.
  ///
  /// In en, this message translates to:
  /// **'Invitations checked on {ok} of {total} relays'**
  String refreshRingAnnouncementInboxPartial(int ok, int total);

  /// Screen-reader announcement at the end of an Invitations refresh when no inbox relay was read in full: each refused the read, did not finish, or could not be reached.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t check invitations on any relay'**
  String get refreshRingAnnouncementInboxNone;

  /// Screen-reader announcement when the user taps the refresh ring with no inbox relay configured, which routes to relay settings.
  ///
  /// In en, this message translates to:
  /// **'No inbox configured'**
  String get refreshRingAnnouncementNoInbox;

  /// Title of the Identity management page (AppBar).
  ///
  /// In en, this message translates to:
  /// **'Identity'**
  String get identityTitle;

  /// Error card shown on the Identity page when the identity provider fails to load.
  ///
  /// In en, this message translates to:
  /// **'Something went wrong loading your identity. Please try again.'**
  String get identityLoadError;

  /// Title of the recovery card shown on the Identity page when no identity exists.
  ///
  /// In en, this message translates to:
  /// **'No Identity'**
  String get identityMissingTitle;

  /// Body of the recovery card shown on the Identity page when no identity exists. 'Haven' is intentionally English (brand name).
  ///
  /// In en, this message translates to:
  /// **'Your identity is gone. Set up a new one to keep using Haven.'**
  String get identityMissingMessage;

  /// Button on the Identity recovery card that restarts onboarding to create a new identity.
  ///
  /// In en, this message translates to:
  /// **'Set Up Identity'**
  String get identitySetUpCta;

  /// Title of the card shown on the Identity page while the phone's secure storage cannot be read (for example just after a restart, before the phone is unlocked). The identity is NOT known to be lost: the title must not suggest it is gone, deleted or missing, and must not ask the user to do anything. 'Yet' signals that it is expected to appear.
  ///
  /// In en, this message translates to:
  /// **'Identity Not Available Yet'**
  String get identityUnreadableTitle;

  /// Body of the card shown on the Identity page while the phone's secure storage cannot be read. Every claim is literal: Haven cannot read the identity at this moment; this is not evidence that it is lost; Haven retries by itself and the identity appears on this page without the user doing anything. Do not suggest the identity is lost or deleted, and do not suggest creating, importing or deleting one — the card offers no button. Calm, plain register. 'Haven' is intentionally English (brand name).
  ///
  /// In en, this message translates to:
  /// **'Haven can’t read your identity on this phone right now. That doesn’t mean it is gone: Haven keeps trying and shows it here as soon as it can be read.'**
  String get identityUnreadableMessage;

  /// Title of the Public Key QR subpage tile on the Identity page (and the QR page AppBar).
  ///
  /// In en, this message translates to:
  /// **'Public Key QR'**
  String get identityPublicKeyQrTitle;

  /// Subtitle of the Public Key QR subpage tile on the Identity page.
  ///
  /// In en, this message translates to:
  /// **'How others invite you to circles'**
  String get identityPublicKeyQrSubtitle;

  /// Title of the Advanced subpage tile on the Identity page (and the Advanced page AppBar).
  ///
  /// In en, this message translates to:
  /// **'Advanced'**
  String get identityAdvancedTitle;

  /// Subtitle of the Advanced subpage tile on the Identity page.
  ///
  /// In en, this message translates to:
  /// **'Public key, secret key, delete'**
  String get identityAdvancedSubtitle;

  /// Title of the combined, always-visible informational notice disclosing that the user's public profile (display name + photo) is public on the Nostr network. Shown in exactly two places (same widget, PublicProfileNotice): onboarding's display-name screen and the Identity settings page. Publishing is unconditional (public-by-default) — there is no opt-in toggle, so this is a neutral disclosure, not a consent prompt.
  ///
  /// In en, this message translates to:
  /// **'Profile is public'**
  String get profileIsPublicNoticeTitle;

  /// Body of the combined public-profile disclosure notice (see profileIsPublicNoticeTitle). Must not imply an opt-in/toggle exists — publishing a saved name/photo is unconditional.
  ///
  /// In en, this message translates to:
  /// **'Your display name and photo are visible to anyone on the Nostr network, not just members of your circles. Share only what you\'re comfortable making public.'**
  String get profileIsPublicNoticeBody;

  /// Snackbar shown on the Advanced identity page when exporting the secret key fails. 'secret key' is the nsec; do not soften this wording.
  ///
  /// In en, this message translates to:
  /// **'Failed to export secret key. Please try again.'**
  String get identityAdvancedExportError;

  /// Title of the confirmation dialog before permanently deleting the identity.
  ///
  /// In en, this message translates to:
  /// **'Delete Identity?'**
  String get identityAdvancedDeleteTitle;

  /// Body of the delete-identity confirmation dialog. 'secret key' is the nsec; preserve this exact warning wording. The middle sentence was corrected: the profile photo is not on a relay at all — it is a blob on a Blossom image host (haven-core/src/profile/blossom.rs) for which no delete request exists, so naming relays as the only destination mis-stated where the photo survives. Keep the two destinations distinct in translation. 'any image host it was uploaded to' (corrected 2026-11-16): Haven tries a short ordered list of image hosts and moves to the next one when an upload fails, and an upload that timed out may still have been stored, so a photo can sit on more than one host. Do not name a host, and do not say or imply it is exactly one.
  ///
  /// In en, this message translates to:
  /// **'This deletes your identity and all circle data from this phone. Anything already published under it stays where it is: your name and keys on the relays that have them, your photo on any image host it was uploaded to. Make sure you have backed up your secret key if you want to recover this identity later.'**
  String get identityAdvancedDeleteBody;

  /// Confirm button in the delete-identity dialog.
  ///
  /// In en, this message translates to:
  /// **'Delete'**
  String get identityAdvancedDeleteConfirm;

  /// Snackbar confirming the identity was deleted.
  ///
  /// In en, this message translates to:
  /// **'Identity deleted'**
  String get identityAdvancedDeletedSnack;

  /// Snackbar shown when deleting the identity fails.
  ///
  /// In en, this message translates to:
  /// **'Failed to delete identity. Please try again.'**
  String get identityAdvancedDeleteError;

  /// Label of the disabled delete button, and the spoken announcement, while the identity is being deleted.
  ///
  /// In en, this message translates to:
  /// **'Deleting your identity…'**
  String get identityAdvancedDeletingProgress;

  /// Snackbar confirming an arbitrary labelled value (e.g. 'Public key') was copied to the clipboard.
  ///
  /// In en, this message translates to:
  /// **'{label} copied to clipboard'**
  String identityAdvancedCopiedToClipboard(String label);

  /// Security warning snackbar shown after copying the secret key (nsec) to the clipboard. Preserve this exact wording; do not soften it.
  ///
  /// In en, this message translates to:
  /// **'Secret key copied. Warning: other apps may read your clipboard. Paste it somewhere safe and clear your clipboard.'**
  String get identityAdvancedSecretCopiedWarning;

  /// Body shown on the Advanced identity page (and QR page) when no identity exists.
  ///
  /// In en, this message translates to:
  /// **'No identity is set up.'**
  String get identityAdvancedMissingBody;

  /// Field label above the npub public-key value on the Advanced identity page.
  ///
  /// In en, this message translates to:
  /// **'Public Key'**
  String get identityAdvancedPublicKeyLabel;

  /// Field label above the hex public-key value on the Advanced identity page. 'hex' is intentionally English (technical term).
  ///
  /// In en, this message translates to:
  /// **'Public Key (hex)'**
  String get identityAdvancedPublicKeyHexLabel;

  /// Label interpolated into the copy-confirmation snackbar when the public key (npub or hex) is copied.
  ///
  /// In en, this message translates to:
  /// **'Public key'**
  String get identityAdvancedCopyValue;

  /// Tooltip on the button that copies the npub public key on the Advanced identity page.
  ///
  /// In en, this message translates to:
  /// **'Copy public key'**
  String get identityAdvancedCopyPublicKeyTooltip;

  /// Tooltip on the button that copies the hex public key on the Advanced identity page. 'hex' is intentionally English (technical term).
  ///
  /// In en, this message translates to:
  /// **'Copy hex'**
  String get identityAdvancedCopyHexTooltip;

  /// Section title of the secret-key (nsec) card on the Advanced identity page. Preserve this exact wording.
  ///
  /// In en, this message translates to:
  /// **'Secret Key'**
  String get identityAdvancedSecretKeyTitle;

  /// Warning text in the secret-key (nsec) card. Preserve this exact wording; do not soften it.
  ///
  /// In en, this message translates to:
  /// **'Your secret key gives full access to your identity. Never share it with anyone.'**
  String get identityAdvancedSecretKeyWarning;

  /// Button that reveals (exports) the secret key (nsec) on the Advanced identity page. Preserve this exact wording.
  ///
  /// In en, this message translates to:
  /// **'Reveal Secret Key'**
  String get identityAdvancedRevealSecretKey;

  /// Button that hides the revealed secret key (nsec) on the Advanced identity page. Preserve this exact wording.
  ///
  /// In en, this message translates to:
  /// **'Hide Secret Key'**
  String get identityAdvancedHideSecretKey;

  /// Tooltip on the button that copies the revealed secret key (nsec). Preserve this exact wording.
  ///
  /// In en, this message translates to:
  /// **'Copy secret key'**
  String get identityAdvancedCopySecretKeyTooltip;

  /// Destructive button at the bottom of the Advanced identity page that starts identity deletion.
  ///
  /// In en, this message translates to:
  /// **'Delete Identity'**
  String get identityAdvancedDeleteIdentityCta;

  /// Message shown on the Public Key QR page when the identity provider fails to load.
  ///
  /// In en, this message translates to:
  /// **'Something went wrong loading your public key. Please try again.'**
  String get qrCodeLoadError;

  /// Field label above the selectable npub on the Public Key QR page.
  ///
  /// In en, this message translates to:
  /// **'Your public key'**
  String get qrCodeYourPublicKeyLabel;

  /// Heading of the plain-language explainer on the Public Key QR page.
  ///
  /// In en, this message translates to:
  /// **'What is this?'**
  String get qrCodeWhatIsThisTitle;

  /// First explainer paragraph on the Public Key QR page. 'Haven' and 'Nostr' are intentionally English (brand/protocol names).
  ///
  /// In en, this message translates to:
  /// **'Haven runs on Nostr, an open network with no company account or sign-up behind it. Your identity is just a pair of keys: a secret key only you hold, and this public key made from it.'**
  String get qrCodeExplainerKeys;

  /// Second explainer paragraph on the Public Key QR page.
  ///
  /// In en, this message translates to:
  /// **'Your public key works like a username that is safe to share. People scan this code, or paste your public key, to invite you to a circle. Sharing it cannot reveal where you are. Your display name and photo are already public, so this adds nothing.'**
  String get qrCodeExplainerUsername;

  /// Label of the display-name text field, on the Identity page and on the onboarding create-identity screen. A persistent label, so the field's purpose is still announced by screen readers once text has been entered and the hint is no longer visible.
  ///
  /// In en, this message translates to:
  /// **'Display Name'**
  String get displayNameCardTitle;

  /// Error text shown in the display-name card when the display name fails to load.
  ///
  /// In en, this message translates to:
  /// **'Could not load your display name. Try again later.'**
  String get displayNameCardLoadError;

  /// Hint inside the display-name text field.
  ///
  /// In en, this message translates to:
  /// **'Enter your display name'**
  String get displayNameCardHint;

  /// Accessible label/tooltip on the circular save button when the display name matches the saved value.
  ///
  /// In en, this message translates to:
  /// **'Display name saved'**
  String get displayNameCardSavedLabel;

  /// Accessible label/tooltip on the circular save button when there are unsaved edits.
  ///
  /// In en, this message translates to:
  /// **'Save display name'**
  String get displayNameCardSaveLabel;

  /// Accessible label/tooltip on the circular save button while a save is in flight.
  ///
  /// In en, this message translates to:
  /// **'Saving display name'**
  String get displayNameCardSavingLabel;

  /// Accessible label/tooltip on the circular save button after a save failed.
  ///
  /// In en, this message translates to:
  /// **'Save failed. Retry'**
  String get displayNameCardRetryLabel;

  /// Screen-reader announcement when the display name is saved successfully.
  ///
  /// In en, this message translates to:
  /// **'Display name saved'**
  String get displayNameCardSavedAnnouncement;

  /// Assertive screen-reader announcement when saving the display name fails.
  ///
  /// In en, this message translates to:
  /// **'Save failed, try again'**
  String get displayNameCardSaveFailedAnnouncement;

  /// Snackbar confirming the npub public key was copied to the clipboard from the QR widget.
  ///
  /// In en, this message translates to:
  /// **'Public key copied to clipboard'**
  String get npubQrCopiedSnack;

  /// Button beneath the QR code that copies the npub public key to the clipboard.
  ///
  /// In en, this message translates to:
  /// **'Copy public key'**
  String get npubQrCopyButton;

  /// Snackbar confirming a public key (npub) was copied to the clipboard after a long press: on a circle member's row in the member list, or on a person's row in the list of invitations not sent (missedInvitationsTitle).
  ///
  /// In en, this message translates to:
  /// **'Public key copied to clipboard'**
  String get circleMemberPublicKeyCopied;

  /// Accessibility action spoken by screen readers for the long press that copies a public key (npub) to the clipboard: on a circle member's row, or on a person's row in the list of invitations not sent (missedInvitationsTitle).
  ///
  /// In en, this message translates to:
  /// **'Copy public key'**
  String get circleMemberCopyPublicKeyHint;

  /// Action in the member detail bottom sheet that reveals the local-nickname editor for that member (docs/PUBLIC_PROFILE_MIGRATION_PLAN.md §6.3 D6).
  ///
  /// In en, this message translates to:
  /// **'Set Nickname'**
  String get circleMemberSetNicknameMenuItem;

  /// Action in the member detail bottom sheet that copies that member's public key (npub) to the clipboard.
  ///
  /// In en, this message translates to:
  /// **'Copy Public Key'**
  String get circleMemberCopyPublicKeyMenuItem;

  /// Generic error shown when a batched member-profile refresh fails. Never surfaces the raw underlying error (Security Rule 8).
  ///
  /// In en, this message translates to:
  /// **'Could not refresh profiles. Please try again.'**
  String get memberProfileRefreshErrorGeneric;

  /// AppBar/header title of the member detail bottom sheet opened from a circle member row.
  ///
  /// In en, this message translates to:
  /// **'Member Details'**
  String get memberDetailSheetTitle;

  /// Hint text inside the nickname text field in the member detail sheet.
  ///
  /// In en, this message translates to:
  /// **'Enter a nickname'**
  String get memberNicknameSheetHint;

  /// Persistent label (InputDecoration.labelText) of the nickname text field in the member detail sheet, so the field's purpose is still announced by screen readers once text has been entered and the hint is no longer visible.
  ///
  /// In en, this message translates to:
  /// **'Nickname'**
  String get memberNicknameSheetLabel;

  /// Accessible label/tooltip on the circular save button beside the nickname field in the member detail sheet, when there are unsaved edits.
  ///
  /// In en, this message translates to:
  /// **'Save nickname'**
  String get memberNicknameSheetSave;

  /// Accessible label/tooltip on the clear (x) icon inside the nickname field in the member detail sheet; tapping it only empties the field; the nickname is removed when the emptied field is saved with the save button.
  ///
  /// In en, this message translates to:
  /// **'Clear nickname'**
  String get memberNicknameSheetClear;

  /// Screen-reader announcement when a member's local nickname is saved successfully.
  ///
  /// In en, this message translates to:
  /// **'Nickname saved'**
  String get memberNicknameSheetSavedAnnouncement;

  /// Screen-reader announcement when saving an empty nickname field has removed a member's local nickname override.
  ///
  /// In en, this message translates to:
  /// **'Nickname cleared'**
  String get memberNicknameSheetClearedAnnouncement;

  /// Accessible label/tooltip on the circular save button beside the nickname field when the field matches the member's saved local nickname.
  ///
  /// In en, this message translates to:
  /// **'Nickname saved'**
  String get memberNicknameSheetSavedLabel;

  /// Accessible label/tooltip on the circular save button beside the nickname field when the field is empty and the member has no saved local nickname.
  ///
  /// In en, this message translates to:
  /// **'No nickname set'**
  String get memberNicknameSheetNoneLabel;

  /// Accessible label/tooltip on the circular save button beside the nickname field while the nickname is being saved.
  ///
  /// In en, this message translates to:
  /// **'Saving nickname'**
  String get memberNicknameSheetSavingLabel;

  /// Accessible label/tooltip on the circular save button beside the nickname field after saving or clearing the nickname failed; tapping it tries again.
  ///
  /// In en, this message translates to:
  /// **'Nickname not saved. Retry'**
  String get memberNicknameSheetRetryLabel;

  /// Assertive screen-reader announcement when saving or clearing a member's local nickname fails.
  ///
  /// In en, this message translates to:
  /// **'Nickname not saved, try again'**
  String get memberNicknameSheetSaveFailedAnnouncement;

  /// Label shown beneath the QR code inviting others to scan it to add the user.
  ///
  /// In en, this message translates to:
  /// **'Scan to add me'**
  String get npubQrScanLabel;

  /// Accessibility label for the npub QR code group. Use the same term for 'public key' as qrCodeYourPublicKeyLabel.
  ///
  /// In en, this message translates to:
  /// **'QR code for your public key'**
  String get npubQrSemanticsLabel;

  /// Title of the confirmation dialog before removing the profile photo.
  ///
  /// In en, this message translates to:
  /// **'Remove profile photo?'**
  String get photoHeaderRemoveTitle;

  /// Body of the remove-profile-photo confirmation dialog. Updated for the public-profile migration: the photo is now a public Nostr/Blossom profile picture, not something shared privately within circles (docs/PUBLIC_PROFILE_MIGRATION_PLAN.md §6.5). 'any server it was uploaded to' (corrected 2026-11-16): Haven tries a short ordered list of image servers and moves to the next one when an upload fails, and an upload that timed out may still have been stored, so the file can sit on more than one server. Haven sends no delete request to any of them. Do not name a server, and do not say or imply it is exactly one.
  ///
  /// In en, this message translates to:
  /// **'This takes your photo off your public profile. The image file stays on any server it was uploaded to, and copies others already downloaded stay with them.'**
  String get photoHeaderRemoveBody;

  /// Action that opens the photo picker to change the profile photo.
  ///
  /// In en, this message translates to:
  /// **'Edit Photo'**
  String get photoHeaderEditPhoto;

  /// Action (and dialog confirm button) that removes the profile photo.
  ///
  /// In en, this message translates to:
  /// **'Remove'**
  String get photoHeaderRemove;

  /// Accessibility label for a tappable profile photo that opens it full screen: the user's own photo on the Identity page, and a circle member's photo in the member detail sheet.
  ///
  /// In en, this message translates to:
  /// **'View profile photo'**
  String get photoHeaderViewPhotoSemantics;

  /// Accessibility label for the avatar when no photo is set and tapping it opens the picker.
  ///
  /// In en, this message translates to:
  /// **'Add profile photo'**
  String get photoHeaderAddPhotoSemantics;

  /// Accessibility label for the camera badge that opens the photo picker.
  ///
  /// In en, this message translates to:
  /// **'Change profile photo'**
  String get photoHeaderChangePhotoSemantics;

  /// Spoken accessibility announcement (screen reader only, never shown as text) confirming the new profile photo was saved on this device. Says nothing about publishing.
  ///
  /// In en, this message translates to:
  /// **'Photo updated.'**
  String get avatarPickerPhotoUpdatedAnnouncement;

  /// Spoken accessibility announcement (screen reader only, never shown as text) confirming the profile photo was removed on this device. Says nothing about publishing.
  ///
  /// In en, this message translates to:
  /// **'Photo removed.'**
  String get avatarPickerPhotoRemoved;

  /// Snackbar shown when removing the profile photo fails.
  ///
  /// In en, this message translates to:
  /// **'Could not remove your photo. Please try again.'**
  String get avatarPickerRemoveError;

  /// Generic snackbar shown when picking or setting a new profile photo fails.
  ///
  /// In en, this message translates to:
  /// **'Could not update your photo. Please try again.'**
  String get avatarPickerUpdateError;

  /// Toolbar title of the native square crop/rotate editor for the profile photo.
  ///
  /// In en, this message translates to:
  /// **'Crop photo'**
  String get avatarPickerCropTitle;

  /// iOS done button title in the native crop editor.
  ///
  /// In en, this message translates to:
  /// **'Done'**
  String get avatarPickerCropDone;

  /// iOS cancel button title in the native crop editor.
  ///
  /// In en, this message translates to:
  /// **'Cancel'**
  String get avatarPickerCropCancel;

  /// Tooltip on the close button of the full-screen avatar viewer.
  ///
  /// In en, this message translates to:
  /// **'Close'**
  String get avatarFullscreenClose;

  /// Accessibility label for the full-screen avatar image.
  ///
  /// In en, this message translates to:
  /// **'Profile photo, full screen'**
  String get avatarFullscreenSemantics;

  /// Fallback text shown in the full-screen avatar viewer when the image fails to decode.
  ///
  /// In en, this message translates to:
  /// **'Couldn\'t load photo'**
  String get avatarFullscreenLoadError;

  /// Empty-state message shown on the map when the user declined the location prominent disclosure.
  ///
  /// In en, this message translates to:
  /// **'Turn on location to see yourself and your circles on the map.'**
  String get mapLocationOffMessage;

  /// Label of the small status pill shown in the map's bottom-left corner, beside the map controls and never covering the map, while a GPS fix is being acquired after the user accepted the location disclosure.
  ///
  /// In en, this message translates to:
  /// **'Getting location...'**
  String get mapGettingLocation;

  /// Title of the calm banner shown in the map's bottom-left corner, never covering the map, when the user declined the location disclosure (an 'off' choice, not an error).
  ///
  /// In en, this message translates to:
  /// **'Location is off'**
  String get mapLocationOffTitle;

  /// Title of the error banner shown in the map's bottom-left corner, never covering the map, when a GPS or location-service failure occurs.
  ///
  /// In en, this message translates to:
  /// **'Location Error'**
  String get mapLocationErrorTitle;

  /// Error message shown when the current location could not be fetched and can be retried.
  ///
  /// In en, this message translates to:
  /// **'Location temporarily unavailable'**
  String get mapLocationUnavailable;

  /// Title of the map's location-access banner when the blocker is Haven's own location PERMISSION rather than the device location toggle. Must read as distinct from mapLocationOffTitle ('Location is off'), because the two have different remedies and the pair is the only thing telling the user which settings screen to open. Keep it short — it sits above a two-line body in a banner that must not dominate the map. Avoid blaming the user; state the capability that is missing.
  ///
  /// In en, this message translates to:
  /// **'Haven can\'t use your location'**
  String get mapLocationNoPermissionTitle;

  /// Body of the map's location-access banner when the DEVICE-WIDE location provider was switched off mid-session (Android LocationManager.isLocationEnabled false / iOS Location Services off). Distinct from mapLocationOffMessage, which is the calm first-run empty state for a user who declined the disclosure and has never shared: this one reports a change that already happened — sharing was working and has stopped. Two facts must survive translation: (a) the blocker is the DEVICE's location setting, not a Haven permission, and (b) the user's circles are no longer receiving their location. The remedy verb should match whatever the platform's own location toggle is called in this locale. Paired with title mapLocationOffTitle and the action label commonOpenSettings.
  ///
  /// In en, this message translates to:
  /// **'Location is off on this device, so Haven has stopped sharing your location with your circles. Turn location on to start again.'**
  String get mapLocationSharingStoppedServiceOff;

  /// Body of the map's location-access banner when Haven's location permission is not granted but can still be requested (geolocator LocationPermission.denied / unableToDetermine). Paired with title mapLocationNoPermissionTitle and the action label commonOpenSettings. Contrast with mapLocationSharingStoppedPermissionSettings, which covers the permanently-denied case where the app can no longer prompt. Do not say 'location is off' here — the device location service IS on in this state, and saying otherwise sends the user to the wrong screen.
  ///
  /// In en, this message translates to:
  /// **'Haven no longer has permission to use your location, so sharing has stopped. Allow location access to start again.'**
  String get mapLocationSharingStoppedPermission;

  /// Body of the map's location-access banner when Haven's location permission is permanently denied (Android 'Don't ask again' / iOS 'Never'), so the app can no longer show a permission prompt and the ONLY remedy is the system settings screen. Paired with title mapLocationNoPermissionTitle and the action label commonOpenSettings. Must not promise an in-app prompt. 'system settings' should match the OS's own naming in this locale.
  ///
  /// In en, this message translates to:
  /// **'Location access for Haven is turned off in system settings, so sharing has stopped. Allow it there to start again.'**
  String get mapLocationSharingStoppedPermissionSettings;

  /// Body of the map's location-access banner when BOTH blockers are present: the device location provider is off AND Haven's permission is not granted. Deliberately names both remedies rather than picking one, because fixing only one leaves the user still blocked and with no explanation. Paired with title mapLocationOffTitle and the action label commonOpenSettings. Keep both clauses — do not collapse them into a single generic 'check your settings'.
  ///
  /// In en, this message translates to:
  /// **'Haven has stopped sharing your location. Turn location on for this device and allow Haven to use it.'**
  String get mapLocationSharingStoppedBoth;

  /// Body of the map's location-access banner when location updates stopped and the platform checks that would name the cause themselves failed, so Haven genuinely does not know why. Honest by construction: it must state the observable fact and offer both things to check, and must NEVER assert a specific cause. Paired with the existing title mapLocationErrorTitle and the action label commonTryAgain.
  ///
  /// In en, this message translates to:
  /// **'Haven has stopped receiving your location, so sharing has stopped. Check that location is on and that Haven is allowed to use it.'**
  String get mapLocationSharingStoppedUnknown;

  /// Screen-reader-only announcement (SemanticsService.sendAnnouncement) fired once when location access returns and the map's location-access banner disappears. Nothing is drawn for this string — a live region announces its own APPEARANCE but not its removal, so without this a TalkBack/VoiceOver user is told that sharing stopped and never told that it resumed. Keep it a short complete sentence pair; it is spoken, never read. Do not include an action — there is nothing left to do. MUST BE CAUSE-NEUTRAL: it fires on recovery from ANY blocked state, so it must not name which blocker cleared. Saying 'location is back on' is WRONG in the permission-only cases, where the device location toggle was never off — that is the same wrong-cause imprecision the other six strings in this group exist to prevent, and here it is spoken aloud to someone who cannot see the screen to check.
  ///
  /// In en, this message translates to:
  /// **'Haven can use your location again. Sharing has resumed.'**
  String get mapLocationAccessRestoredAnnouncement;

  /// Title of the banner shown when the device clock is preventing or silently breaking location sharing. Short headline (fits one or two lines beside an icon). Names the phone as the thing that is wrong, because that is the only thing the user can act on. Address the DEVICE, not the user — the fault is the phone's, and blaming the user reads badly in a security app.
  ///
  /// In en, this message translates to:
  /// **'This phone\'s clock is wrong'**
  String get clockSkewTitle;

  /// Banner body when a relay refused something this phone sent because of its time (typically a clock running fast) and no relay accepted that same thing: a location, a change to a circle, the user's KeyPackage or one of their relay lists. Which of them it was is not said, so both consequences stay possibilities: keep 'may' twice. 'Relays' are the Nostr servers Haven publishes to; keep the term your locale's Haven UI already uses. The last sentence is the remedy and must stay actionable: on iOS this is Settings > General > Date & Time > Set Automatically, on Android Settings > System > Date & time > Set time automatically — use whatever wording your locale's OS actually shows. No placeholders and no numbers: the measured magnitude is deliberately never rendered.
  ///
  /// In en, this message translates to:
  /// **'Relays reject the time this phone stamps on what Haven sends, so your location may not reach your circles and others may not be able to invite you. Turn on automatic date and time in system settings to fix it.'**
  String get clockSkewBodyRejected;

  /// Banner body when TWO OR MORE independent circle members consistently report times ahead of this device (a clock running slow). The one-member case is a DIFFERENT string (clockSkewBodyDisagreement) because a single peer cannot tell us whose clock is wrong; this one may accuse this phone precisely because several members agree. Crucially this fault is INVISIBLE: the send succeeds and the data then expires early, so the wording must convey 'sent but partly or wholly wasted', and MUST NEVER imply the send failed — that is the distinction from clockSkewBodyRejected, and the two bodies must not be merged. 'Expire' refers to the short time-to-live (just under four minutes) carried on each location update; a slow clock shortens it by the amount the clock is behind. 'Some or all' is exact and must keep both halves: at a smaller lag a member who is online still sees each location but one who checks in later can find it already expired, and once the lag reaches the whole time-to-live nobody sees any of them. Same remedy sentence as clockSkewBodyRejected; keep it identical in your locale so the fix reads the same in both faults.
  ///
  /// In en, this message translates to:
  /// **'This phone is running behind the rest of your circles, so the locations it sends expire early, and your circles can miss some or all of them. Turn on automatic date and time in system settings to fix it.'**
  String get clockSkewBodyBehind;

  /// Screen-reader announcement spoken once when the clock warning (clockSkewBodyRejected or clockSkewBodyBehind) clears. A live region announces its appearance but never its removal, so this is the only signal a screen-reader user gets. Say only that the clock problem is gone: do not add that sharing works again or that others can invite the user, which this does not prove.
  ///
  /// In en, this message translates to:
  /// **'The clock problem is gone.'**
  String get clockSkewResolvedAnnouncement;

  /// Title of the clock banner in the ONE-OTHER-MEMBER case, where Haven has heard from exactly one other member and therefore CANNOT tell whose clock is wrong — this phone's or theirs. It MUST NOT accuse this phone: that is what the other title (clockSkewTitle) is for, and it is used only when two or more members independently agree. Say 'one of your circles', NEVER 'this circle': the verdict is app-global (it is fed by every circle at once), so the banner can be on screen while the map is showing a different circle than the one the disagreement came from. Short headline (fits one or two lines beside an icon). 'Circle' is Haven's word for a sharing group and is already translated elsewhere in this file — reuse that term, in the plural.
  ///
  /// In en, this message translates to:
  /// **'A clock in one of your circles is wrong'**
  String get clockSkewTitleDisagreement;

  /// Banner body paired with clockSkewTitleDisagreement: exactly one other member has been heard from, so the disagreement is certain but the CULPRIT is not. Three hard accuracy limits, all of which a careless translation breaks. (1) NEVER say this phone's clock is wrong, only that the two disagree. (2) NEVER say anything IS being lost: one member cannot show which phone is behind, and below just under four minutes of disagreement a member who is online still receives every location — hence 'can expire', a possibility, never 'expire'. Compare clockSkewBodyBehind, which DOES assert real loss and is used only when several members agree. (3) The remedy is deliberately hedged: fixing this phone's clock only rules THIS phone out; it cannot fix the other member's. 'Two minutes' is the real alert threshold (120 seconds) — keep the number. 'Expire' refers to a short time-to-live carried on each location update. Use the same words for the automatic-date-and-time setting as clockSkewBodyRejected does in your locale (on iOS Settings > General > Date & Time > Set Automatically, on Android Settings > System > Date & time > Set time automatically).
  ///
  /// In en, this message translates to:
  /// **'This phone\'s clock and another member\'s disagree by two minutes or more. If this phone\'s is the wrong one, the locations it sends can expire before anyone sees them. Turn on automatic date and time in system settings to make sure this phone is not the one that is wrong.'**
  String get clockSkewBodyDisagreement;

  /// Screen-reader announcement spoken once when the ONE-OTHER-MEMBER clock banner clears. Separate from clockSkewResolvedAnnouncement because that one says Haven 'is sharing your location again', which would be an over-claim here: in this case sharing may never have stopped at all (see clockSkewBodyDisagreement). It must ALSO not claim the clocks now agree: the banner can clear because a second member was heard and re-attributed the outlier, while the disagreeing sample is still live. So it states only that the WARNING is gone — the one thing that is certainly true — and says nothing about circles or clocks agreeing. Spoken, never read; keep it one short sentence and offer no action — there is nothing left to do.
  ///
  /// In en, this message translates to:
  /// **'The clock warning is gone.'**
  String get clockSkewDisagreementResolvedAnnouncement;

  /// Headline of the sharing status card in Circle details when BOTH directions of location sharing have stopped: this device is neither sending nor receiving updates for the circle (a dropped connection, a change waiting for a relay, or a previous connection still closing). Do not merge with the two directional headlines — saying 'has stopped' when only one direction is broken would be inaccurate.
  ///
  /// In en, this message translates to:
  /// **'Location sharing has stopped'**
  String get sharingHealthTitleStopped;

  /// Headline of the sharing status card when this device's location updates are not reaching the circle — because they are failing, or because Haven is holding them back on purpose (a removal not yet made, a departure not yet completed, updates not yet processed). Receiving may still be working, so this must NOT claim that all of sharing stopped.
  ///
  /// In en, this message translates to:
  /// **'Your location is not being shared'**
  String get sharingHealthTitleNotSending;

  /// Headline of the map banner shown when other members' locations have stopped arriving. This device may still be sending its own, so this must NOT claim that all of sharing stopped.
  ///
  /// In en, this message translates to:
  /// **'You are not receiving locations'**
  String get sharingHealthTitleNotReceiving;

  /// Body of the sharing-health map banner, under one hour. IMPORTANT: this ONE body is rendered under ALL THREE headlines (sharingHealthTitleStopped, sharingHealthTitleNotSending, sharingHealthTitleNotReceiving), so it must carry NO subject and NO verb agreeing with one — a translation that supplies a subject such as 'sharing' reads as a mismatch under the 'you are not receiving' headline, where the thing that stopped is the receiving. Keep it a bare noun phrase. 'About' is deliberate: the age is measured from the last delivery Haven can actually prove — a relay-acknowledged publish or a decrypted peer location — never from the moment a fault was noticed, because a fault noticed just now on a circle that has been silent for half an hour must not be dated 'a moment ago'. An 'update' here is one location message in either direction.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{No updates for about 1 minute} other{No updates for about {count} minutes}}'**
  String sharingHealthNoUpdatesMinutes(int count);

  /// Body of the sharing-health map banner when the gap is hours (under one day). Same subject-less rule as sharingHealthNoUpdatesMinutes — read that description first.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{No updates for about 1 hour} other{No updates for about {count} hours}}'**
  String sharingHealthNoUpdatesHours(int count);

  /// Body of the sharing-health map banner when the gap is a day or more. Same subject-less rule as sharingHealthNoUpdatesMinutes — read that description first.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{No updates for about 1 day} other{No updates for about {count} days}}'**
  String sharingHealthNoUpdatesDays(int count);

  /// Label of the single remedy button on the sharing-health map banner. Keep it short — it sits on one line inside the banner, next to a spinner while it runs. Prefer an imperative verb where the locale forms button labels that way; languages that label buttons with a verbal noun (Japanese 修復, Arabic إصلاح) should use their own convention rather than forcing an imperative. The word must be the same one that appears in sharingHealthRepairScheduled.
  ///
  /// In en, this message translates to:
  /// **'Repair'**
  String get sharingHealthRepairAction;

  /// Shown in the sharing status card AND spoken by the screen reader (folded into its live label), Circle details, right after the user presses sharingHealthRepairAction. Nothing has been sent yet: the phone makes the repair, a key update for itself, once no change to the circle has arrived for about a minute, so never say it was sent or made. 'Changes' are to the circle itself (members, relays, keys), not locations or messages. Every other member applies the repair only when they next RECEIVE it, minutes later or longer if a phone is asleep. Must not promise instant recovery — do not translate as 'fixed' or 'sharing restored'. Promise nothing about what was sent before, and never 'secure again', 'locked out' or anything implying past traffic becomes unreadable to anyone. 'Repair' must match sharingHealthRepairAction.
  ///
  /// In en, this message translates to:
  /// **'Haven will repair this circle once no other changes to it are arriving. The others will catch up when their phones have picked up the repair.'**
  String get sharingHealthRepairScheduled;

  /// Shown in the sharing status card AND spoken (folded into its live label), Circle details. Displayed when the repair ran but the key-change step declined for a reason that will clear on its own — the circle changed too recently, it is busy, or it was already repaired recently. It exists so a tap is never SILENT. Must not sound like a failure and must not invite an immediate retry; the second sentence carries that. Keep it short: it is read aloud after the fault line.
  ///
  /// In en, this message translates to:
  /// **'Nothing to repair right now. Haven will keep trying.'**
  String get sharingHealthRepairNothingToDo;

  /// Screen-reader announcement spoken once when the user has tapped Repair on the sharing-health banner and the banner is STILL showing afterwards. Without it, a screen-reader user gets no signal at all that the remedy did not work — the banner is a live region, which announces its appearance but never its persistence. Must not blame the user or promise a retry will help; it only reports the outcome.
  ///
  /// In en, this message translates to:
  /// **'Location sharing is still not working.'**
  String get sharingHealthRepairUnresolvedAnnouncement;

  /// Screen-reader announcement spoken once when the sharing-health banner clears. A live region announces its appearance but never its removal, so this is the only signal a screen-reader user gets that sharing recovered.
  ///
  /// In en, this message translates to:
  /// **'Location sharing is working again.'**
  String get sharingHealthResumedAnnouncement;

  /// Banner title when this phone could not load a circle's encrypted state. The circle is not deleted; the banner's Try Again button (commonTryAgain) retries loading it. Must not suggest removing or re-creating the circle.
  ///
  /// In en, this message translates to:
  /// **'Haven can’t open this circle right now'**
  String get sharingHealthTitleQuarantined;

  /// Banner body under sharingHealthTitleQuarantined. Reassures that the circle still exists; must not suggest removing or re-creating it, and must not name a technical cause.
  ///
  /// In en, this message translates to:
  /// **'Something went wrong loading this circle on this phone. The circle is still here.'**
  String get sharingHealthBodyQuarantined;

  /// Banner title when an admin of the selected circle disbanded (ended) it: nothing is sent to or received from it again. The banner offers no button; the remedy is leaving the circle from the circle-details sheet.
  ///
  /// In en, this message translates to:
  /// **'This circle has ended'**
  String get sharingHealthTitleDisbanded;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleDisbanded. Deliberately does not name the admin. 'Leave' must match leaveCircleConfirm / the sheet's Leave button (circleDetailsLeaveCircle), which is just below this card. Must not suggest that the circle can be repaired or rejoined.
  ///
  /// In en, this message translates to:
  /// **'An admin ended this circle, so nothing is shared with it any more. Leave it to remove it from this phone.'**
  String get sharingHealthBodyDisbanded;

  /// Title of the sharing status card in Circle details when the person using this phone is no longer a member of the circle: they were removed from it, and did not ask to leave. Calm and plain, gender-neutral address. Must not say or hint WHO removed them, and must not blame anyone. Do not soften it into 'paused' or 'having trouble': they are out of the circle.
  ///
  /// In en, this message translates to:
  /// **'You’re no longer in this circle'**
  String get sharingHealthTitleRemoved;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleRemoved. True because this phone sends nothing to the circle and can read nothing new from it; accepting a new invitation to the same circle restores it here; leaving only removes it from this phone and sends nothing. 'Leave' must match leaveCircleConfirm / the sheet's Leave button (circleDetailsLeaveCircle), which is just below this card. Do not name who removed them. 'If' is load-bearing: do not promise that anyone will invite them again. The card has no button.
  ///
  /// In en, this message translates to:
  /// **'Nothing is shared with this circle any more. If you’re invited again, accepting the invitation brings it back. Leave it to remove it from this phone.'**
  String get sharingHealthBodyRemoved;

  /// Accessibility hint spoken for the Try Again button on the banner shown when Haven could not load a circle (sharingHealthTitleQuarantined). Says what the button does: it tries to load the circle again. Must not promise it will work.
  ///
  /// In en, this message translates to:
  /// **'Tries to load this circle again'**
  String get sharingHealthQuarantineRetryHint;

  /// Screen-reader announcement spoken once when the user tapped Try Again on the could-not-load-circle banner and the circle still could not be loaded. Reports the outcome only; must not blame the user or promise a retry will help.
  ///
  /// In en, this message translates to:
  /// **'Haven still can’t open this circle.'**
  String get sharingHealthQuarantineRetryFailedAnnouncement;

  /// Title of the sharing status card when this phone's encryption library halted the circle for good: it neither sends nor receives updates here, and this is remembered across restarts. Say it stopped working on THIS phone only — the circle may still work for the other members. Do not name a technical cause.
  ///
  /// In en, this message translates to:
  /// **'This circle stopped working on this phone'**
  String get sharingHealthTitleUnrecoverable;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleUnrecoverable; the card's button is legacyCircleRecreateCta. True because the circle is repaired in place only when an admin removes this phone's person and adds them back (a member still listed cannot simply be added again), and re-creating touches nothing of the old circle. 'Admins' must match the circle's Admin badge (circleMemberAdmin). Must not invite a retry: no button is offered, and waiting or pressing again does not help. Do not mention encryption internals.
  ///
  /// In en, this message translates to:
  /// **'Haven can no longer send or receive updates in this circle on this phone. Ask one of its admins to remove you and add you back. If no one can, make a new circle with the same people.'**
  String get sharingHealthBodyUnrecoverable;

  /// Title of the sharing status card when this phone has looked for the circle's missing change on the relays three times, each time with a complete answer, and found nothing that lets it read the others' updates. Say 'can't read', never 'is broken' or 'has ended'.
  ///
  /// In en, this message translates to:
  /// **'Haven can’t read this circle’s updates'**
  String get sharingHealthTitleStalled;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleStalled. 'Seems' is load-bearing: a flood of junk traffic can look the same, so keep the hedge. 'Couldn't find it on the relays' = three complete searches came back empty. The remedy is a re-join by an admin; the last sentence covers a phone whose person is the only admin. Must not invite a retry: no button is offered, and waiting or pressing again does not help. Stalled is NOT terminal: it clears on its own if the circle's state moves on, so never write that it will not fix itself. 'Admins' must match circleMemberAdmin.
  ///
  /// In en, this message translates to:
  /// **'This phone seems to have missed a change to the circle and couldn’t find it on the relays. Ask one of its admins to remove you and add you back. If no one can, make a new circle with the same people.'**
  String get sharingHealthBodyStalled;

  /// Title of the sharing status card when Haven itself holds a circle in both directions to protect the user's location (nothing is sent to it and nothing is routed from it). Used with sharingHealthBodyCollision and sharingHealthBodyCannotCheck.
  ///
  /// In en, this message translates to:
  /// **'Haven paused this circle'**
  String get sharingHealthTitlePaused;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitlePaused when the circle's routing problem is recorded and stands until the circle itself is left (the sheet's Leave button is the remedy; 'Leaving' must match leaveCircleConfirm / circleDetailsLeaveCircle). Rejoining needs a new invitation, as leaveCircleDialogBody says. Never claim that two circles share an identifier or name the other circle: a storage fault reads the same and such a claim could be false.
  ///
  /// In en, this message translates to:
  /// **'Haven found a problem with this circle on this phone and stopped sharing with it to keep your location private. Leaving the circle is the only way to fix this. To join it again, you’ll need a new invitation.'**
  String get sharingHealthBodyCollision;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitlePaused when the check itself failed (a storage read did not answer); nothing was recorded, and the next read checks again. No remedy and no button: do not suggest leaving, deleting or re-creating the circle. Never claim two circles share an identifier.
  ///
  /// In en, this message translates to:
  /// **'Haven couldn’t check this circle on this phone, so it paused sharing with it to keep your location private. It checks again on its own.'**
  String get sharingHealthBodyCannotCheck;

  /// Title of the sharing status card after the user asked to leave and while Haven finishes the leave. Gender-neutral address.
  ///
  /// In en, this message translates to:
  /// **'You’re leaving this circle'**
  String get sharingHealthTitleLeaving;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleLeaving. True because nothing is sent from the moment the leave is asked, the leave is bounded at about a day, and the circle is then removed from this phone. Keep 'about': it is a bound, not a promise of an exact time. No button.
  ///
  /// In en, this message translates to:
  /// **'Nothing is shared with this circle while Haven finishes leaving it. This can take about a day. The circle disappears from this phone when it’s done.'**
  String get sharingHealthBodyLeaving;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleNotSending when a removal the user asked for was dropped unmade and someone it named is still in the circle; the change card below it (changeNoticeHeading) offers the choices. Receiving still works, so do not say all sharing stopped. Never say the person was removed. 'Anyone you tried to remove' is deliberately number-neutral.
  ///
  /// In en, this message translates to:
  /// **'A removal you asked for wasn’t made, so Haven has paused sharing your location with this circle to keep it from anyone you tried to remove.'**
  String get sharingHealthBodyRemovalUnmade;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Same situation as sharingHealthBodyRemovalUnmade, used when no change card is shown for it, so the body points to the circle's member list instead. Never say the person was removed.
  ///
  /// In en, this message translates to:
  /// **'A removal you asked for wasn’t made, so Haven has paused sharing your location with this circle to keep it from anyone you tried to remove. Open the member list to see who is still in the circle.'**
  String get sharingHealthBodyRemovalUnmadeNoNotice;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleNotSending: a member left and the change that removes them is not made yet; until it is, nothing is sent to the circle. Receiving still works. 'Someone' is gender-neutral; keep it so.
  ///
  /// In en, this message translates to:
  /// **'Someone left this circle and their departure hasn’t been completed. Until it is, Haven doesn’t share your location with this circle.'**
  String get sharingHealthBodyDepartureDue;

  /// Title of the sharing status card when the circle's relays changed while Haven was in the background: until Haven finishes switching (sharingHealthBodyAwaitsForeground says when), nothing is sent for this circle in the background. Say 'background' explicitly; sharing while the app is open is not affected.
  ///
  /// In en, this message translates to:
  /// **'Background sharing is paused for this circle'**
  String get sharingHealthTitleBackgroundPaused;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleBackgroundPaused. 'Its' is the circle. True because the switch ends with the next full pass that is not cut short, which runs while Haven stays open or, with the permission below, in the background. The reader already has Haven open, so say 'while it's open', never 'when you open it'. 'Allowed to restart sharing on its own' is one fixed term, worded the same in every text that uses it: background sharing is on, both location-sharing notices are accepted (the background one in its current version), Haven has the location permission it needs to work while closed ('Allow all the time' on Android 11 or newer, any location access on older Android, 'Always' on iPhone), and on Android neither the user nor Haven itself has stopped Haven's sharing since Haven was last opened, as far as Haven can tell. In the term, 'it' is always Haven. 'Isn't shared in the background' is about this circle only.
  ///
  /// In en, this message translates to:
  /// **'Its relays changed while Haven was in the background. Haven finishes switching while it’s open, or in the background when it’s allowed to restart sharing on its own. Until then this circle isn’t shared in the background.'**
  String get sharingHealthBodyAwaitsForeground;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleStopped: a change to the circle (an invite, a removal, a relay change, a repair, or this phone's routine key update after joining) is waiting for a relay's confirmation, and until then the circle is held in BOTH directions. Do not say 'yet', 'soon' or that it will be confirmed: it may never be. 'Allowed to restart sharing on its own' is one fixed term, worded the same in every text that uses it: background sharing is on, both location-sharing notices are accepted (the background one in its current version), Haven has the location permission it needs to work while closed ('Allow all the time' on Android 11 or newer, any location access on older Android, 'Always' on iPhone), and on Android neither the user nor Haven itself has stopped Haven's sharing since Haven was last opened, as far as Haven can tell. In the term, 'it' is always Haven. Never write that Haven tries 'only' then.
  ///
  /// In en, this message translates to:
  /// **'A change to this circle is waiting for a relay to confirm it. Until then, Haven isn’t sending your location to this circle or showing new locations from it. It keeps trying while Haven is open, and in the background when Haven is allowed to restart sharing on its own.'**
  String get sharingHealthBodyAwaitingRelays;

  /// Headline of the sharing status card when every relay of the circle refused this phone's last send unless Haven signs in to it. Haven doesn't sign in for circle messages, so waiting does not help. Not a fault of the user, the circle or the phone. Say 'relays' as the relay page does.
  ///
  /// In en, this message translates to:
  /// **'This circle’s relays won’t take Haven’s messages'**
  String get sharingHealthTitleRelaysRequireAuth;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleRelaysRequireAuth. 'Sign in' is the app proving to a relay which account it belongs to: there is no password, no account to create and nothing the user can do about it, so avoid a term that suggests a login screen. Not signing in is Haven's choice, made for privacy: signing in would tell the relay which account sends the messages. Do not write that Haven cannot. Do not say that nothing arrives from the circle: locations may still come in. The last sentence is the only remedy (the card's button is legacyCircleRecreateCta).
  ///
  /// In en, this message translates to:
  /// **'This circle’s relays accept messages only from apps that sign in to them. Haven doesn’t sign in to send circle messages, because that would show the relays who sends them. So your location and changes can’t reach this circle. To keep sharing with these people, make a new circle.'**
  String get sharingHealthBodyRelaysRequireAuth;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleStopped: a relay accepted the change and Haven is applying it. 'Updates wait' covers both directions. Say 'sent' (a relay accepted it), never 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'A relay accepted a change to this circle and Haven is finishing it. Until then, this circle’s updates wait.'**
  String get sharingHealthBodyAcknowledged;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleStopped: a change was prepared but could not be recorded, so it was never sent; it is undone at a later attempt or at the latest the next time Haven starts. 'Updates wait' covers both directions.
  ///
  /// In en, this message translates to:
  /// **'A change to this circle couldn’t be saved, so it wasn’t sent. Haven sorts it out, at the latest the next time it starts; until then this circle’s updates wait.'**
  String get sharingHealthBodyStagedWithoutRecord;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleNotSending: this phone holds received updates for the circle it has not processed yet, and sends nothing until it has. It cannot tell a slow case from a stuck one, so promise neither a quick end nor a fault.
  ///
  /// In en, this message translates to:
  /// **'This phone has updates for this circle that it hasn’t been able to process. Until it has, Haven doesn’t share your location with this circle.'**
  String get sharingHealthBodyStoredInput;

  /// Shown in the sharing status card at the top of the Circle details sheet (circleDetailsTitle) and spoken as one sentence with its title by a screen reader. Body under sharingHealthTitleStopped: a previous connection is still shutting down, and only one may run at a time. Restarting the phone is the one remedy true on every platform (closing the app does not always end it), so keep 'phone', not 'app'.
  ///
  /// In en, this message translates to:
  /// **'Haven is still closing its last connection, so location sharing is paused. It resumes once that finishes. Restarting your phone always clears it.'**
  String get sharingHealthBodySessionHeld;

  /// Accessibility hint spoken for the Repair button in the sharing status card, describing what it does. Any member can run it — name no role. 'May' is load-bearing: several checks decline the key step silently, so never make it a promise. Make no claim about earlier messages or about anyone being locked out. Replaces sharingHealthRepairHint, which named the admin.
  ///
  /// In en, this message translates to:
  /// **'Reconnects to the relays, retries sending your location, and may give this circle new encryption keys'**
  String get sharingHealthRepairHintAnyMember;

  /// Screen-reader announcement (spoken only) for the selected circle, made while its Circle details sheet is closed, when a sharing problem appears or is still there when the user comes back to the app. 'Circle details' must match circleDetailsButtonTooltip. One or two short sentences; no technical cause.
  ///
  /// In en, this message translates to:
  /// **'Location sharing needs attention in this circle. Open Circle details to see why.'**
  String get sharingHealthAttentionAnnouncement;

  /// Screen-reader announcement (spoken only, never shown) made while the Circle details sheet is closed, the first time a note about changes appears for a circle — any circle, not only the selected one. {circleName} is the circle's name, passed without bidi isolates because this is speech. 'Details' must match circleDetailsButtonTooltip. Never say the change was the user's: some notes are about changes by others.
  ///
  /// In en, this message translates to:
  /// **'Something about recent changes to {circleName} needs your attention. Open that circle’s details to read it.'**
  String changeNoticeArrivedAnnouncement(String circleName);

  /// Accessible name (and tooltip) of a Circle details button while its circle has a sharing problem or a note about changes: the selected circle's details button, and the button on a circle's row in the open selector list. The row itself, and the button beside the closed selector that is about a circle other than the selected one, use circleRowAttentionSemantics. 'Circle details' must match circleDetailsButtonTooltip. The badge itself has no text, so this is its only name.
  ///
  /// In en, this message translates to:
  /// **'Circle details, needs attention'**
  String get circleDetailsAttentionTooltip;

  /// Accessible name of a circle row in the circle selector list while that circle has a sharing problem or a note about changes; also the accessible name (and tooltip) of the button beside the closed selector that marks a circle other than the selected one and opens its details. {circleName} is that circle's name; the placeholder lets word order follow the language. Not bidi-isolated: a semantics label, shown only as that button's tooltip.
  ///
  /// In en, this message translates to:
  /// **'{circleName}, needs attention'**
  String circleRowAttentionSemantics(String circleName);

  /// Heading of the card in Circle details that lists notes about changes to the circle. Some notes are about changes by others, so do not say 'your changes'.
  ///
  /// In en, this message translates to:
  /// **'Changes to this circle'**
  String get changeNoticeHeading;

  /// One line of the change card. A change that removed someone — the user's removal, the removal of someone who left, or a change whose kind this phone did not record — was undone because every relay refused it. The conditional 'if it removed someone' is what keeps this true for all three; do not drop it. 'They' is gender- and number-neutral.
  ///
  /// In en, this message translates to:
  /// **'A change to this circle didn’t go through. If it removed someone, they’re still in the circle and can see what’s shared with it.'**
  String get changeNoteRemovalUndone;

  /// One line of the change card. A change that removed nobody was undone: every relay refused it, or none could be reached for a day. 'If it was yours' — the note does not say whose change it was.
  ///
  /// In en, this message translates to:
  /// **'A change to this circle didn’t go through, so nothing changed. If it was yours, make it again if you still want it.'**
  String get changeNoteChangeUndone;

  /// One line of the change card. A change may have been accepted by a relay without this phone ever learning so; keep both 'may's. Offers no remedy.
  ///
  /// In en, this message translates to:
  /// **'A change to this circle may have reached the others without this phone knowing, so this phone may be out of step with them.'**
  String get changeNoteMayBeOutOfStep;

  /// One line of the change card. The invitee is on the member list with no invitation left to send; only removing and re-adding them helps. 'Someone' is gender-neutral. Say 'sent' (a relay accepted it), never 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'Someone you invited is listed in this circle but can’t join, because Haven can’t send their invitation. Remove them and add them again.'**
  String get changeNoteReinviteOwed;

  /// One line of the change card: a change was prepared but could not be recorded, so it was never sent.
  ///
  /// In en, this message translates to:
  /// **'A change to this circle couldn’t be saved, so it wasn’t sent.'**
  String get changeNoteChangeUnrecorded;

  /// One line of the change card. A queued change was taken out unmade (its author is no longer an admin, or a person it removes is already gone — including removed by hand). 'May already have been made' covers the second case.
  ///
  /// In en, this message translates to:
  /// **'A change waiting to be made in this circle was cancelled because it could no longer be made as asked. It may already have been made another way.'**
  String get changeNoteQueuedChangeDropped;

  /// One line of the change card: changes are queued and the step that would release them failed. They are still queued.
  ///
  /// In en, this message translates to:
  /// **'Some changes to this circle are still waiting to be made.'**
  String get changeNoteQueuedChangesHeld;

  /// One line of the change card. A removal the user asked for was taken out unmade, and someone it named may still be in the circle and able to read it. Never say the person was removed. 'Anyone you tried to remove' is number-neutral.
  ///
  /// In en, this message translates to:
  /// **'A removal you asked for in this circle wasn’t made. Anyone you tried to remove may still be in the circle.'**
  String get changeNoteQueuedRemovalDropped;

  /// One line of the change card. Another member's change won and the user's was withdrawn; the note does not say which kind of change, so do not guess.
  ///
  /// In en, this message translates to:
  /// **'Another member’s change to this circle replaced one of yours, so yours wasn’t made. Make it again if you still want it.'**
  String get changeNoteChangeWithdrawn;

  /// One line of the change card. No relay the invited person receives invitations on ever confirmed the invitation, and Haven no longer sends it: only removing and adding the person again makes a new one. A relay may still hold it (an answer can be lost), so never say it was not sent, and never that it was lost. 'The person', 'them' and 'they' are one person of unknown gender, not named. The relays are theirs, not the user's: only they can change them. Say 'sent' (a relay accepted it), never 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'Haven couldn’t confirm that an invitation to this circle was sent. If the person hasn’t joined, remove them and add them again to send a new one. If that doesn’t help, they may need to change the relays they receive invitations on.'**
  String get changeNoteWelcomeOwed;

  /// One line of the change card. Every relay the invited person receives invitations on refused the invitation for its size, so Haven stopped sending it. The person is listed in the circle but has not joined. The order matters: first the invited person gets a relay that accepts larger messages among the relays they receive invitations on, then the user removes them and adds them again. 'Larger messages' is a technical size, not longer texts. Keep 'every relay': one that took it would be enough. 'The invited person', 'them' and 'they' are one person of unknown gender, not named. Do not say the circle is full. Say 'sent' (a relay accepted it), never 'delivered'. State no size.
  ///
  /// In en, this message translates to:
  /// **'An invitation to this circle couldn’t be sent, because it is too large for every relay the invited person receives invitations on. Adding them again won’t help on its own. First, they need to receive invitations on a relay that accepts larger messages. Then you can remove them and add them again.'**
  String get changeNoteWelcomeTooLarge;

  /// One line of the change card. An invitation was cancelled because the change that adds everyone on it would be too large for the circle's relays to carry. Nobody was added; do not say that nothing was sent. Never state a number of people or members (the limit is a size, not a count), never mention relays or servers, never suggest removing and adding anyone again, and never say 'delivered'.
  ///
  /// In en, this message translates to:
  /// **'An invitation waiting to be sent from this circle was cancelled because the circle can’t take everyone it would add. Nobody was added.'**
  String get changeNoteCircleFull;

  /// Information line in the change card (no button; it clears by itself). Some updates sent to the circle could not be opened on this phone. Do not say whose they were.
  ///
  /// In en, this message translates to:
  /// **'Some recent updates sent to this circle couldn’t be opened on this phone.'**
  String get changeNoteUnreadLocation;

  /// Label in the change card followed by the names of the people a dropped removal named who are still listed in the circle. Part of the card's spoken label. Keep the colon or the locale's equivalent list introducer.
  ///
  /// In en, this message translates to:
  /// **'Still in the circle:'**
  String get changeNoticeStillInCircleLabel;

  /// Button in the change card, offered only to an admin, that removes again the people a dropped removal named who are still in the circle.
  ///
  /// In en, this message translates to:
  /// **'Remove again'**
  String get changeNoticeRemoveAgain;

  /// Button beside changeNoteRemovalUndone in the change card: closes Circle details and shows the circle's member list.
  ///
  /// In en, this message translates to:
  /// **'Review members'**
  String get changeNoticeReviewMembers;

  /// Button in the change card after a dropped removal: the user chooses to leave the people in the circle. It opens a confirmation (changeNoticeKeepConfirmTitle). 'Them' is number- and gender-neutral.
  ///
  /// In en, this message translates to:
  /// **'Keep them in the circle'**
  String get changeNoticeKeepMembers;

  /// Title of the confirmation dialog for changeNoticeKeepMembers. Never promise that sharing resumes or starts now: another hold may still stop it. Never say the people were removed.
  ///
  /// In en, this message translates to:
  /// **'Keep them in the circle?'**
  String get changeNoticeKeepConfirmTitle;

  /// Body of the keep-them confirmation dialog: confirming lifts only the pause this removal caused. Never promise that sharing resumes or starts now — another hold (a pending change, an ended circle, leaving) may still stop it. Never say the people were removed. The dialog's default button is commonCancel.
  ///
  /// In en, this message translates to:
  /// **'Haven will no longer pause sharing with this circle because of this removal. Anyone you tried to remove who is still in the circle stays in it and can see your location whenever Haven shares it with this circle.'**
  String get changeNoticeKeepConfirmBody;

  /// Confirm button of the keep-them dialog (shown in the error colour). Never promise that sharing resumes; never say the people were removed.
  ///
  /// In en, this message translates to:
  /// **'Keep them'**
  String get changeNoticeKeepConfirmAction;

  /// Secondary line on a circle member's row in the members list, giving the age of their last known location. Shown only once the location is older than the threshold the map marker's age pill uses, so the list and the map never disagree. Deliberately expressed in minutes at every age (e.g. '90 minutes ago' rather than '1 hour ago') to match that pill exactly.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{Last seen 1 minute ago} other{Last seen {count} minutes ago}}'**
  String circleMemberLastSeenMinutes(int count);

  /// Generic fallback name for a member marker (used in the 'Open in Apple Maps' prompt) when the member has no display name.
  ///
  /// In en, this message translates to:
  /// **'this location'**
  String get mapThisLocation;

  /// Generic fallback name spoken to assistive technology when recentering the map on a member who has no display name.
  ///
  /// In en, this message translates to:
  /// **'member'**
  String get mapMemberFallbackName;

  /// Title of the iOS confirmation sheet asking whether to open a member's location in Apple Maps. {label} is the member's display name or a generic fallback. 'Apple Maps' is intentionally English (brand name).
  ///
  /// In en, this message translates to:
  /// **'Open {label} in Apple Maps?'**
  String mapOpenInAppleMapsTitle(String label);

  /// Subtitle of the iOS Apple Maps confirmation sheet, clarifying that only the coordinate is shared. 'Apple Maps' is intentionally English (brand name).
  ///
  /// In en, this message translates to:
  /// **'Only the map coordinate is sent to Apple Maps, never a name or identity.'**
  String get mapOpenInAppleMapsBody;

  /// Confirm action on the iOS Apple Maps sheet that opens the coordinate in Apple Maps. 'Apple Maps' is intentionally English (brand name).
  ///
  /// In en, this message translates to:
  /// **'Open in Apple Maps'**
  String get mapOpenInAppleMapsConfirm;

  /// Snackbar shown when opening the coordinate in Apple Maps fails. 'Maps' refers to Apple Maps, intentionally English (brand name).
  ///
  /// In en, this message translates to:
  /// **'Could not open Maps'**
  String get mapOpenMapsError;

  /// Tooltip on the map zoom-in button.
  ///
  /// In en, this message translates to:
  /// **'Zoom in'**
  String get mapControlsZoomIn;

  /// Tooltip on the map zoom-out button.
  ///
  /// In en, this message translates to:
  /// **'Zoom out'**
  String get mapControlsZoomOut;

  /// Tooltip on the map recenter button in the vertical map controls.
  ///
  /// In en, this message translates to:
  /// **'Recenter'**
  String get mapControlsRecenter;

  /// Tooltip on the floating recenter button (the FAB variant of the recenter control).
  ///
  /// In en, this message translates to:
  /// **'Recenter on my location'**
  String get mapControlsRecenterFab;

  /// Accessibility label for the button that expands the map's attribution credits and licence.
  ///
  /// In en, this message translates to:
  /// **'Map credits and licence'**
  String get mapAttributionCreditsButton;

  /// Accessibility label for the user's own location marker on the map.
  ///
  /// In en, this message translates to:
  /// **'Your location marker'**
  String get userLocationMarkerSemantics;

  /// Accessibility label for the user's own PROVISIONAL location marker: the phone's last known position, drawn as a hollow ring while a fresh fix is still being acquired and replaced by the ordinary marker (userLocationMarkerSemantics) when it arrives. It must say two things: that the position is approximate (where the phone last was, not a current reading), and how old it is. {count} is that age in whole minutes; 0 means under a minute. The visible marker shows the same age as a short pill (memberMarkerMinutesShort).
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =0{Your approximate location, from less than a minute ago} =1{Your approximate location, from 1 minute ago} other{Your approximate location, from {count} minutes ago}}'**
  String userLocationMarkerApproximateSemantics(int count);

  /// Compact age pill on a member marker for minutes, e.g. '5m'. The 'm' suffix is intentionally English (a compact time abbreviation).
  ///
  /// In en, this message translates to:
  /// **'{count}m'**
  String memberMarkerMinutesShort(int count);

  /// Expanded last-seen age, in minutes, read by screen readers for a member marker.
  ///
  /// In en, this message translates to:
  /// **'{count, plural, =1{1 minute ago} other{{count} minutes ago}}'**
  String memberMarkerMinutesAgoSemantics(int count);

  /// Accessibility label for an on-screen member marker that has a display name. {name} is the member's display name.
  ///
  /// In en, this message translates to:
  /// **'{name} member marker'**
  String memberMarkerNamedSemantics(String name);

  /// Accessibility label for an on-screen member marker with no display name (never the initials, which can be a pubkey fragment).
  ///
  /// In en, this message translates to:
  /// **'Member marker'**
  String get memberMarkerGenericSemantics;

  /// Accessibility label for an on-screen member marker including its last-seen age. {base} is the named or generic marker label; {age} is the expanded relative age (e.g. '5 minutes ago').
  ///
  /// In en, this message translates to:
  /// **'{base}, last seen {age}'**
  String memberMarkerLastSeenSemantics(String base, String age);

  /// Accessibility label for an off-screen member marker. Spoken by screen readers; tapping recenters the map on the member. {name} is the member's display name; {direction} is one of the localized compass* strings. The compass bearing is real geography and reads the same in every language and layout direction.
  ///
  /// In en, this message translates to:
  /// **'{name} is off-screen to the {direction}, tap to view'**
  String memberMarkerOffScreenSemantics(String name, String direction);

  /// Accessibility label for an off-screen member marker when no display name is known. {direction} is one of the localized compass* strings.
  ///
  /// In en, this message translates to:
  /// **'A member is off-screen to the {direction}, tap to view'**
  String memberMarkerOffScreenGenericSemantics(String direction);

  /// Compass direction 'north', inserted as {direction} in the off-screen member accessibility labels. A real-world bearing; translate to the natural cardinal-direction word.
  ///
  /// In en, this message translates to:
  /// **'north'**
  String get compassNorth;

  /// Compass direction 'north-east', inserted as {direction} in the off-screen member accessibility labels. A real-world bearing; translate to the natural intercardinal-direction word.
  ///
  /// In en, this message translates to:
  /// **'north-east'**
  String get compassNorthEast;

  /// Compass direction 'east', inserted as {direction} in the off-screen member accessibility labels. A real-world bearing; translate to the natural cardinal-direction word.
  ///
  /// In en, this message translates to:
  /// **'east'**
  String get compassEast;

  /// Compass direction 'south-east', inserted as {direction} in the off-screen member accessibility labels. A real-world bearing; translate to the natural intercardinal-direction word.
  ///
  /// In en, this message translates to:
  /// **'south-east'**
  String get compassSouthEast;

  /// Compass direction 'south', inserted as {direction} in the off-screen member accessibility labels. A real-world bearing; translate to the natural cardinal-direction word.
  ///
  /// In en, this message translates to:
  /// **'south'**
  String get compassSouth;

  /// Compass direction 'south-west', inserted as {direction} in the off-screen member accessibility labels. A real-world bearing; translate to the natural intercardinal-direction word.
  ///
  /// In en, this message translates to:
  /// **'south-west'**
  String get compassSouthWest;

  /// Compass direction 'west', inserted as {direction} in the off-screen member accessibility labels. A real-world bearing; translate to the natural cardinal-direction word.
  ///
  /// In en, this message translates to:
  /// **'west'**
  String get compassWest;

  /// Compass direction 'north-west', inserted as {direction} in the off-screen member accessibility labels. A real-world bearing; translate to the natural intercardinal-direction word.
  ///
  /// In en, this message translates to:
  /// **'north-west'**
  String get compassNorthWest;

  /// Generic 'Add' confirmation button label, used to commit a newly entered item (e.g. a relay address).
  ///
  /// In en, this message translates to:
  /// **'Add'**
  String get commonAdd;

  /// Title of the bottom sheet for adding a new Inbox relay address.
  ///
  /// In en, this message translates to:
  /// **'Add Inbox relay'**
  String get addRelaySheetTitleInbox;

  /// Title of the bottom sheet for adding a new KeyPackage relay address. 'KeyPackage' is a Marmot/MLS protocol term, intentionally English (not translated).
  ///
  /// In en, this message translates to:
  /// **'Add KeyPackage relay'**
  String get addRelaySheetTitleKeyPackage;

  /// Title of the bottom sheet for adding a new Profile relay address (the local-only kind-0 lookup/publish category).
  ///
  /// In en, this message translates to:
  /// **'Add Profile relay'**
  String get addRelaySheetTitleProfile;

  /// Text-field hint in the add-relay sheet showing the expected relay URL format. A technical URL example, intentionally English (not translated).
  ///
  /// In en, this message translates to:
  /// **'wss://relay.example.com'**
  String get addRelaySheetHint;

  /// Tooltip on the button that pastes a relay URL from the system clipboard into the add-relay field.
  ///
  /// In en, this message translates to:
  /// **'Paste from clipboard'**
  String get addRelaySheetPasteTooltip;

  /// Validation message shown in the add-relay field when the input is empty, whitespace-only, or only a bare scheme prefix.
  ///
  /// In en, this message translates to:
  /// **'Enter a relay address.'**
  String get addRelaySheetErrorEmpty;

  /// Validation message shown when the user enters an insecure ws:// relay URL. 'wss://' is a technical URL scheme, intentionally English (not translated).
  ///
  /// In en, this message translates to:
  /// **'Use wss:// so traffic to this relay is encrypted.'**
  String get addRelaySheetErrorInsecureScheme;

  /// Validation message shown when the entered relay URL embeds credentials (a user:pass@host form).
  ///
  /// In en, this message translates to:
  /// **'Relay URL must not contain credentials.'**
  String get addRelaySheetErrorHasCredentials;

  /// Validation message shown when the entered relay URL cannot be parsed or does not look like a relay address. 'wss://relay.example.com' is a technical URL example, intentionally English (not translated).
  ///
  /// In en, this message translates to:
  /// **'Enter a relay address like wss://relay.example.com.'**
  String get addRelaySheetErrorInvalidFormat;

  /// Screen-reader label for a user's avatar — the leading fragment of a composed avatar semantics label.
  ///
  /// In en, this message translates to:
  /// **'User avatar'**
  String get avatarSemanticsLabel;

  /// Screen-reader fragment naming whose avatar it is, by their initials; appended after the avatar label.
  ///
  /// In en, this message translates to:
  /// **'for {initials}'**
  String avatarSemanticsFor(String initials);

  /// Screen-reader fragment: the user is currently online (avatar online indicator).
  ///
  /// In en, this message translates to:
  /// **'online'**
  String get avatarSemanticsOnline;

  /// Screen-reader fragment: the user is currently offline (avatar online indicator).
  ///
  /// In en, this message translates to:
  /// **'offline'**
  String get avatarSemanticsOffline;
}

class _AppLocalizationsDelegate
    extends LocalizationsDelegate<AppLocalizations> {
  const _AppLocalizationsDelegate();

  @override
  Future<AppLocalizations> load(Locale locale) {
    return SynchronousFuture<AppLocalizations>(lookupAppLocalizations(locale));
  }

  @override
  bool isSupported(Locale locale) => <String>[
    'ar',
    'de',
    'en',
    'es',
    'fa',
    'fr',
    'hi',
    'ja',
    'ne',
    'pt',
    'ru',
    'tr',
    'ur',
  ].contains(locale.languageCode);

  @override
  bool shouldReload(_AppLocalizationsDelegate old) => false;
}

AppLocalizations lookupAppLocalizations(Locale locale) {
  // Lookup logic when only language code is specified.
  switch (locale.languageCode) {
    case 'ar':
      return AppLocalizationsAr();
    case 'de':
      return AppLocalizationsDe();
    case 'en':
      return AppLocalizationsEn();
    case 'es':
      return AppLocalizationsEs();
    case 'fa':
      return AppLocalizationsFa();
    case 'fr':
      return AppLocalizationsFr();
    case 'hi':
      return AppLocalizationsHi();
    case 'ja':
      return AppLocalizationsJa();
    case 'ne':
      return AppLocalizationsNe();
    case 'pt':
      return AppLocalizationsPt();
    case 'ru':
      return AppLocalizationsRu();
    case 'tr':
      return AppLocalizationsTr();
    case 'ur':
      return AppLocalizationsUr();
  }

  throw FlutterError(
    'AppLocalizations.delegate failed to load unsupported locale "$locale". This is likely '
    'an issue with the localizations generation tool. Please file an issue '
    'on GitHub with a reproducible sample app and the gen-l10n configuration '
    'that was used.',
  );
}
