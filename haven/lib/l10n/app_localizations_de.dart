// ignore: unused_import
import 'package:intl/intl.dart' as intl;
import 'app_localizations.dart';

// ignore_for_file: type=lint

/// The translations for German (`de`).
class AppLocalizationsDe extends AppLocalizations {
  AppLocalizationsDe([String locale = 'de']) : super(locale);

  @override
  String get appearanceTitle => 'Darstellung';

  @override
  String get appearanceThemeHeader => 'Design';

  @override
  String get appearanceThemeSystem => 'Systemstandard';

  @override
  String get appearanceThemeSystemSubtitle =>
      'An deine Geräteeinstellungen anpassen';

  @override
  String get appearanceThemeLight => 'Hell';

  @override
  String get appearanceThemeLightSubtitle => 'Immer das helle Design verwenden';

  @override
  String get appearanceThemeDark => 'Dunkel';

  @override
  String get appearanceThemeDarkSubtitle => 'Immer das dunkle Design verwenden';

  @override
  String get appearanceLanguageTitle => 'Sprache';

  @override
  String get languageSystemDefault => 'Systemstandard';

  @override
  String get commonTryAgain => 'Erneut versuchen';

  @override
  String get commonDismiss => 'Schließen';

  @override
  String get commonSettings => 'Einstellungen';

  @override
  String get commonInvitations => 'Einladungen';

  @override
  String commonPendingInvitations(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString ausstehende Einladungen',
      one: '1 ausstehende Einladung',
    );
    return '$_temp0';
  }

  @override
  String get commonBack => 'Zurück';

  @override
  String get commonContinue => 'Weiter';

  @override
  String get commonSkip => 'Überspringen';

  @override
  String get commonRetry => 'Wiederholen';

  @override
  String onboardingStepOf(int current, int total) {
    final intl.NumberFormat currentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String currentString = currentNumberFormat.format(current);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Schritt $currentString von $totalString';
  }

  @override
  String get onboardingAppName => 'Haven';

  @override
  String get onboardingWelcomeHeadline =>
      'Privates und zensurresistentes Teilen des Standorts.';

  @override
  String get onboardingWelcomeCta => 'Loslegen';

  @override
  String get onboardingValueProp1Title => 'Nur deine Kreise können dich sehen';

  @override
  String get onboardingValueProp2Title => 'Niemand kann es abschalten';

  @override
  String get onboardingValueProp3Title => 'Kein Konto erforderlich';

  @override
  String get onboardingValueProp1Summary =>
      'Auf deinem Gerät verschlüsselt, damit nur die Kreise, die du auswählst, ihn lesen können. Auch die Relays, die ihn weiterleiten, können das nicht.';

  @override
  String get onboardingValueProp2Summary =>
      'Kein zentraler Server. Es läuft über unabhängige Relays. Viele Menschen betreiben sie, deshalb kann kein einzelnes Unternehmen es abschalten.';

  @override
  String get onboardingValueProp3Summary =>
      'Ohne E-Mail, Telefon oder Anmeldung. Dein geheimer Schlüssel verlässt dein Telefon nie. Behalte den anonymen Namen, den Haven auswählt, oder wähle einen eigenen.';

  @override
  String get onboardingCreateIdentityTitle => 'Erstelle deine Identität';

  @override
  String get onboardingCreateIdentityCta => 'Meine Identität erstellen';

  @override
  String get onboardingCreateIdentityLoading => 'Wird eingerichtet …';

  @override
  String get onboardingFinishingSetup => 'Einrichtung wird abgeschlossen …';

  @override
  String get onboardingFinishSetupError =>
      'Die Einrichtung deines Kontos konnte nicht abgeschlossen werden. Prüfe deine Verbindung und versuche es erneut.';

  @override
  String get onboardingFinishSetupClockError =>
      'Die Einrichtung deines Kontos konnte nicht abgeschlossen werden, weil Relays die Uhrzeit dieses Telefons ablehnen. Aktiviere in den Systemeinstellungen die automatische Einstellung von Datum und Uhrzeit und versuche es dann erneut.';

  @override
  String get onboardingCreateIdentityImportPrompt =>
      'Du hast bereits einen Schlüssel?';

  @override
  String get onboardingCreateIdentityImportLink => 'Stattdessen importieren';

  @override
  String get onboardingCreateIdentityError =>
      'Beim Erstellen deiner Identität ist etwas schiefgelaufen. Bitte versuche es erneut.';

  @override
  String get onboardingImportTitle => 'Importiere deinen vorhandenen Schlüssel';

  @override
  String get onboardingImportBody =>
      'Füge den geheimen Schlüssel ein, den du aus einer anderen Haven-kompatiblen App gesichert hast.';

  @override
  String get onboardingImportHint => 'nsec1…';

  @override
  String get onboardingImportCta => 'Importieren';

  @override
  String get onboardingImportLoading => 'Wird importiert …';

  @override
  String get onboardingImportInvalid =>
      'Das sieht nicht nach einem gültigen geheimen Schlüssel aus. Bitte prüfe ihn und versuche es erneut.';

  @override
  String get onboardingImportError =>
      'Wir konnten diesen Schlüssel nicht importieren. Bitte prüfe ihn und versuche es erneut.';

  @override
  String get onboardingDisplayNameHint => 'z. B. Alex';

  @override
  String get onboardingDisplayNameError =>
      'Dieser Name konnte nicht gespeichert werden. Bitte versuche es erneut.';

  @override
  String get onboardingPhotoNotSaved =>
      'Dein Foto konnte nicht gespeichert werden. Du kannst es später unter Einstellungen → Identität hinzufügen.';

  @override
  String get onboardingAddPhotoOptional => 'Foto hinzufügen (optional)';

  @override
  String get commonCancel => 'Abbrechen';

  @override
  String get commonOpenSettings => 'Einstellungen öffnen';

  @override
  String get settingsTitle => 'Einstellungen';

  @override
  String get settingsIdentityTitle => 'Identität';

  @override
  String get settingsRelaysTitle => 'Relays';

  @override
  String get settingsLocationTitle => 'Standort';

  @override
  String get settingsLocationSubtitleOn => 'Teilen im Hintergrund ist an';

  @override
  String get settingsLocationSubtitleOff => 'Nur solange Haven geöffnet ist';

  @override
  String get settingsMapStyleTitle => 'Kartenstil';

  @override
  String get settingsAboutTitle => 'Über';

  @override
  String get diagnosticReportTitle => 'Diagnosebericht';

  @override
  String get diagnosticReportIntro =>
      'Eine kurze Übersicht darüber, wie das Teilen, die Einladungen und die Relays auf diesem Gerät funktionieren, zum Einfügen in einen Fehlerbericht. Der Bericht selbst ist auf Englisch, damit das Haven-Team ihn lesen kann.';

  @override
  String get diagnosticReportPrivacy =>
      'Der Bericht enthält keine Namen, Standorte, Schlüssel oder Relay-Adressen. Haven sendet ihn nie irgendwohin – du allein entscheidest, wer ihn sieht.';

  @override
  String get diagnosticReportBuilding => 'Bericht wird erstellt …';

  @override
  String get diagnosticReportCopy => 'Bericht kopieren';

  @override
  String get diagnosticReportCopied => 'Bericht kopiert';

  @override
  String get settingsDebugOverlayTitle => 'Debug-Log-Overlay';

  @override
  String get settingsDebugOverlaySubtitle =>
      'Log-Ausgabe auf dem Bildschirm anzeigen';

  @override
  String get relaySettingsTitle => 'Relays';

  @override
  String get relaySettingsNoIdentityTitle => 'Keine Identität';

  @override
  String get relaySettingsNoIdentityMessage =>
      'Erstelle zuerst eine Identität, um Relays zu verwalten.';

  @override
  String get relaySettingsLoadIdentityError =>
      'Identität konnte nicht geladen werden.';

  @override
  String get relaySettingsInboxTitle => 'Meine Posteingangs-Relays';

  @override
  String get relaySettingsKeyPackageTitle => 'Meine KeyPackage-Relays';

  @override
  String get relaySettingsProfileTitle => 'Meine Profil-Relays';

  @override
  String get relaySettingsProfileUnderflowTitle => 'Profilabfragen pausiert';

  @override
  String get relaySettingsProfileUnderflowMessage =>
      'Es sind zu wenige Profil-Relays übrig, deshalb werden Namen und Fotos der Mitglieder nicht mehr aktualisiert.';

  @override
  String get relaySettingsProfileUnderflowRestoreButton =>
      'Standard-Profil-Relays wiederherstellen';

  @override
  String get relaySettingsLoadRelaysError =>
      'Relays konnten nicht geladen werden.';

  @override
  String get relaySettingsAddRelay => 'Relay hinzufügen';

  @override
  String get relaySettingsRestoreDefaults => 'Standardwerte wiederherstellen';

  @override
  String get relaySettingsAddRelayError =>
      'Relay konnte nicht hinzugefügt werden.';

  @override
  String get relaySettingsRemoveRelayError =>
      'Relay konnte nicht entfernt werden.';

  @override
  String get relaySettingsRestoreTitle => 'Standard-Relays wiederherstellen?';

  @override
  String relaySettingsRestoreBody(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Deine aktuellen $countString Relays werden durch Havens Standardwerte ersetzt. Dies kann nicht rückgängig gemacht werden.',
      one:
          'Dein aktuelles Relay wird durch Havens Standardwerte ersetzt. Dies kann nicht rückgängig gemacht werden.',
    );
    return '$_temp0';
  }

  @override
  String get relaySettingsRestoreConfirm => 'Wiederherstellen';

  @override
  String get relaySettingsRestoreSuccess => 'Standardwerte wiederhergestellt.';

  @override
  String get relaySettingsRestoreError =>
      'Standardwerte konnten nicht wiederhergestellt werden.';

  @override
  String relaySettingsRemoveTooltip(String url) {
    return '$url entfernen';
  }

  @override
  String get relaySettingsStatusChecking => 'Wird geprüft';

  @override
  String relaySettingsKindLine(String kind, String status) {
    return '$kind: $status';
  }

  @override
  String get relaySettingsKindKeyPackage => 'KeyPackage';

  @override
  String get relaySettingsKindRelayList => 'Relay-Liste';

  @override
  String get relaySettingsKindInboxList => 'Posteingangsliste';

  @override
  String get relaySettingsPresencePublished => 'Veröffentlicht';

  @override
  String get relaySettingsPresenceMissing => 'Fehlt';

  @override
  String get relaySettingsPresenceOutdated => 'Alte Version';

  @override
  String get relaySettingsLookupTitle => 'Such-Relays';

  @override
  String get relaySettingsPublishingHeld =>
      'Haven veröffentlicht deine Relay-Einstellungen und deinen Einladungsschlüssel erst, wenn du nach dem Hinweis zu den Relay-Einstellungen fortfährst';

  @override
  String get relaySettingsStatusNotChecked => 'Nicht geprüft';

  @override
  String get relaySettingsPresencePublishing => 'Wird veröffentlicht …';

  @override
  String get relaySettingsPresenceRefused => 'Vom Relay abgelehnt';

  @override
  String get relaySettingsPresenceUnconfirmed => 'Vom Relay nicht bestätigt';

  @override
  String get relaySettingsPresenceNoAnswer => 'Konnte nicht geprüft werden';

  @override
  String get relaySettingsPresenceHeld => 'Pausiert';

  @override
  String relaySettingsInfoTooltip(String section) {
    return 'Infos zu „$section“';
  }

  @override
  String get relaySettingsInboxInfoWhat =>
      'Wenn dich jemand zu einem Kreis einlädt, wird die Einladung an diese Relays zugestellt. Relays sind unabhängige Server, die Nachrichten weiterleiten. Haven prüft dort, ob neue Einladungen da sind.';

  @override
  String get relaySettingsInboxInfoKeeps =>
      'Haven speichert hier deine Posteingangsliste. Das ist eine kurze öffentliche Notiz, die angibt, welche Relays dein Posteingang sind, damit andere wissen, wohin sie Einladungen schicken können. Eine Kopie geht außerdem an die Such-Relays weiter unten auf dieser Seite. Einladungen werden so versiegelt, dass nur du sie öffnen kannst.';

  @override
  String get relaySettingsInboxInfoMissing =>
      'Wer Haven nutzt, sucht deine Posteingangsliste auf den Such-Relays, und andere Apps suchen sie unter Umständen auf deinen eigenen Relays. Deshalb legt Haven an beiden Stellen eine Kopie ab. Jede Zeile zeigt, ob das jeweilige Relay die aktuelle Version hat.';

  @override
  String get relaySettingsInboxInfoActions =>
      'Du kannst Relays hinzufügen, denen du vertraust, und solche entfernen, die du nicht mehr möchtest. Haven lässt nicht zu, dass du das letzte Relay auf dieser Liste entfernst. Jedes Relay auf dieser Liste ist öffentlich: Jeder kann es in deiner Posteingangsliste sehen. Wenn du ein Relay entfernst, bittet Haven es, deine alte Liste zu löschen.';

  @override
  String get relaySettingsInboxInfoTechnical =>
      'Für technisch Interessierte: Deine Posteingangsliste ist ein Nostr-Event mit kind 10050, und Einladungen kommen als Gift-Wrap-Events mit kind 1059 an.';

  @override
  String get relaySettingsKeyPackageInfoWhat =>
      'Um dich zu einem Kreis hinzuzufügen, braucht die Person, die dich einlädt, deinen Einladungsschlüssel, ein sogenanntes KeyPackage. Haven hinterlegt den Schlüssel auf diesen Relays, damit andere dich auch dann einladen können, wenn dein Handy ausgeschaltet ist.';

  @override
  String get relaySettingsKeyPackageInfoKeeps =>
      'Haven speichert hier zwei Dinge: dein KeyPackage und deine Relay-Liste, eine kurze öffentliche Notiz, die angibt, auf welchen Relays dein KeyPackage liegt. Eine Kopie der Relay-Liste geht außerdem an die Such-Relays. Dein KeyPackage geht nur an die Relays auf dieser Liste. Nachdem es verwendet wurde, ersetzt Haven es durch ein neues, und von Zeit zu Zeit erneuert Haven es auch so.';

  @override
  String get relaySettingsKeyPackageInfoMissing =>
      'Jede Zeile zeigt, ob das jeweilige Relay dein aktuelles KeyPackage und deine aktuelle Relay-Liste hat. Fehlt einem Relay dein KeyPackage oder liegt dort noch ein altes, das Haven ersetzt hat, können Personen, die dort danach suchen, dich möglicherweise nicht einladen.';

  @override
  String get relaySettingsKeyPackageInfoActions =>
      'Du kannst Relays hinzufügen oder entfernen. Haven lässt nicht zu, dass du das letzte Relay auf dieser Liste entfernst. Jedes Relay auf dieser Liste ist öffentlich: Jeder kann es in deiner Relay-Liste sehen. Wenn du ein Relay entfernst, bittet Haven es, deine alte Relay-Liste zu löschen.';

  @override
  String get relaySettingsKeyPackageInfoTechnical =>
      'Für technisch Interessierte: Das KeyPackage ist ein Marmot-Event mit kind 30443, und die Relay-Liste ist ein NIP-65-Event mit kind 10002.';

  @override
  String get relaySettingsProfileInfoWhat =>
      'Wenn du einen Namen oder ein Foto speicherst, sendet Haven dein öffentliches Profil an diese Relays. Haven ruft hier auch die Namen und Fotos anderer Mitglieder ab.';

  @override
  String get relaySettingsProfileInfoKeeps =>
      'Jeder kann dein Profil auf diesen Relays abrufen. Dein Foto selbst liegt auf einem separaten Foto-Server, und dein Profil enthält dessen Webadresse.';

  @override
  String get relaySettingsProfileInfoPrivacy =>
      'Haven sendet dein Profil nur an diese Relays und hält sie getrennt von den Relays, über die deine Einladungen laufen. Da dein Profil öffentlich ist, können andere Apps es anderswohin kopieren. Haven speichert diese Liste auf deinem Handy und veröffentlicht sie nie. Ein Relay hier, über das auch dein übriger Haven-Datenverkehr läuft, ist mit einer Warnung gekennzeichnet.';

  @override
  String get relaySettingsProfileInfoActions =>
      'Du kannst Relays hinzufügen. Havens integrierte Profil-Relays lassen sich nicht entfernen, weil Haven sie jedes Mal wieder hinzufügt. In diesem Abschnitt steht bei den Relays kein Symbol; das Profil, das du gespeichert hast, siehst du auf der Seite „Identität“.';

  @override
  String get relaySettingsProfileInfoTechnical =>
      'Für technisch Interessierte: Dein Profil ist ein Nostr-Event mit kind 0, und das Foto liegt auf einem Blossom-Server.';

  @override
  String get relaySettingsLookupInfoWhat =>
      'Such-Relays sind bekannte öffentliche Relays, auf denen Apps nach den Relays einer Person suchen, wenn sie nur deren Konto kennen. Haven hat sie ausgewählt, und sie sind für alle, die Haven nutzen, dieselben. Haven nutzt sie auch, um die Personen zu finden, die du einlädst.';

  @override
  String get relaySettingsLookupInfoKeeps =>
      'Damit dich auch jemand einladen kann, der nur dein Konto kennt, kopiert Haven deine Posteingangsliste und deine Relay-Liste unverändert hierher. Wenn diese Listen ein privates Relay nennen, ist dessen Name auch hier sichtbar. In dieser Rolle kopiert Haven nur diese beiden Listen hierher. Einige Such-Relays gehören auch zu Havens Standard-Relays für Posteingang und KeyPackage; solange sie auf deinen Listen stehen, enthalten sie auch das, was in diesen Abschnitten beschrieben ist.';

  @override
  String get relaySettingsLookupInfoMissing =>
      'Jede Zeile zeigt, ob das jeweilige Relay die aktuelle Version beider Listen hat. Fehlen sie einem Such-Relay oder liegen dort alte Versionen, finden dich Personen, die dort suchen, möglicherweise nicht. Ein Relay kann in mehr als einem Abschnitt erscheinen; jeder Abschnitt zeigt nur, was für diese Rolle nötig ist.';

  @override
  String get relaySettingsLookupInfoActions =>
      'Diese Liste ist fest in Haven eingebaut, daher kannst du sie hier nicht ändern. Die Posteingangs- und KeyPackage-Relays weiter oben legst du selbst fest.';

  @override
  String get relaySettingsLookupInfoTechnical =>
      'Für technisch Interessierte: Haven kopiert deine Events mit kind 10050 und kind 10002 auf diese Relays; kind 30443 geht nur an deine KeyPackage-Relays.';

  @override
  String get relaySettingsLegendTitle => 'Was die Symbole bedeuten';

  @override
  String get relaySettingsLegendCurrent =>
      'Veröffentlicht: Dieses Relay hat die aktuelle Version.';

  @override
  String get relaySettingsLegendPublishing =>
      'Wird veröffentlicht: Haven hat es gesendet und wartet darauf, dass das Relay es bestätigt.';

  @override
  String get relaySettingsLegendChecking =>
      'Wird geprüft oder noch nicht geprüft: Haven fragt das Relay gerade, was es hat, oder hat es noch nicht gefragt.';

  @override
  String get relaySettingsLegendNotOnRelay =>
      'Noch nicht auf diesem Relay: Es fehlt, es ist eine alte Version, das Relay hat es abgelehnt oder das Relay hat es nicht bestätigt. Tippe auf ein Symbol, um zu sehen, was davon zutrifft. Haven prüft das bei jedem Start. Solange Haven geöffnet ist, prüft es außerdem etwa alle 10 Minuten dein KeyPackage und etwa alle 30 Minuten deine Listen. Was das Relay dann noch braucht, sendet Haven erneut. Hat ein Relay dein KeyPackage abgelehnt oder nicht bestätigt, wartet Haven möglicherweise länger, bevor es das KeyPackage erneut sendet. Haven kann dein KeyPackage auch im Hintergrund senden, wenn Haven das Teilen von selbst wieder starten darf. Wenn eines deiner Relays das weiterhin anzeigt, kannst du es durch ein anderes ersetzen.';

  @override
  String get relaySettingsLegendKeyPackageClock =>
      'Wenn die Uhr dieses Telefons vorging, als dein KeyPackage erstellt wurde, können andere dich anfangs möglicherweise nicht einladen, auch dort nicht, wo dein KeyPackage als veröffentlicht angezeigt wird. Unter Umständen müssen sie warten, bis die tatsächliche Zeit den Zeitpunkt erreicht, den dieses Telefon damals angezeigt hat.';

  @override
  String get relaySettingsLegendNoAnswer =>
      'Konnte nicht geprüft werden: Das Relay hat nicht geantwortet, vielleicht weil du offline bist oder es ausgefallen ist. Haven fragt bei der nächsten Prüfung erneut.';

  @override
  String get relaySettingsLegendHeld =>
      'Pausiert: Haven veröffentlicht das vorerst nicht. Ein Hinweis auf dieser Seite erklärt, warum.';

  @override
  String get relaySettingsHeldNoRelays =>
      'Haven kann eine Liste weiter oben, die keine Relays enthält, nirgends veröffentlichen. Wähle bei jeder leeren Liste „Standardwerte wiederherstellen“, um sie wieder zu veröffentlichen.';

  @override
  String get relaySettingsHeldNotYetPublished =>
      'Haven hat eine deiner Relay-Listen noch nicht veröffentlicht. Das geschieht bei der nächsten Prüfung.';

  @override
  String relaySettingsCheckSettled(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Relay-Prüfung abgeschlossen. $count Relays sind nicht als aktuell bestätigt.',
      one:
          'Relay-Prüfung abgeschlossen. 1 Relay ist nicht als aktuell bestätigt.',
      zero: 'Relay-Prüfung abgeschlossen. Alles ist aktuell.',
    );
    return '$_temp0';
  }

  @override
  String relaySettingsAddedRelayUpToDate(String relay) {
    return '$relay ist aktuell.';
  }

  @override
  String relaySettingsAddedRelayNotUpToDate(String relay) {
    return '$relay ist nicht als aktuell bestätigt. Die zugehörige Zeile zeigt, warum.';
  }

  @override
  String get relaySettingsEmptyTitle => 'Keine Relays konfiguriert';

  @override
  String get relaySettingsEmptyMessage =>
      'Du brauchst mindestens ein Relay, damit andere dich erreichen können. Tippe unten, um die Haven-Standardwerte wiederherzustellen.';

  @override
  String get relaySettingsProfileContaminationTooltip =>
      'Hier läuft auch anderer Haven-Datenverkehr';

  @override
  String relaySettingsProfileContaminationSemantics(String url) {
    return 'Warnung: Über $url läuft auch dein übriger Haven-Datenverkehr, sodass dieses Relay dein Profil mit diesem Datenverkehr verknüpfen könnte';
  }

  @override
  String get relaySettingsInboxRefused =>
      'Dieses Relay hat Haven deine Einladungen nicht lesen lassen. Entferne es oder füge ein weiteres Relay hinzu.';

  @override
  String get relaySettingsInboxRefusedTooltip =>
      'Hat Haven die Einladungen nicht lesen lassen';

  @override
  String relaySettingsInboxRefusedSemantics(String url) {
    return 'Warnung: $url hat Haven deine Einladungen nicht lesen lassen';
  }

  @override
  String get relaySettingsInboxAllRefusedTitle =>
      'Keines deiner Posteingangs-Relays hat Haven deine Einladungen lesen lassen';

  @override
  String get relaySettingsInboxAllRefusedMessage =>
      'An dich gesendete Einladungen erreichen dich erst, wenn eines deiner Posteingangs-Relays Haven sie lesen lässt. Stelle die Standardwerte wieder her oder füge ein weiteres Relay hinzu.';

  @override
  String get locationSettingsTitle => 'Standort';

  @override
  String get locationSettingsDisabledSnack =>
      'Teilen im Hintergrund deaktiviert';

  @override
  String get locationSettingsEnabledSnack => 'Teilen im Hintergrund aktiviert';

  @override
  String get locationSettingsNotificationDeniedSnack =>
      'Das Teilen im Hintergrund benötigt eine Benachrichtigung, damit Android es weiterlaufen lässt. Es ist vorerst aus. Aktiviere Benachrichtigungen für Haven, um es einzuschalten.';

  @override
  String get locationSettingsBatteryOptSnack =>
      'Aktiviert. Die Akkuoptimierung kann das Teilen auf manchen Telefonen pausieren. Schließe Haven von der Akkuoptimierung aus, damit es zuverlässig bleibt.';

  @override
  String get locationSettingsBatteryOptNote =>
      'Die Akkuoptimierung ist für Haven weiterhin aktiviert. Manche Telefone stoppen damit ohne Vorwarnung das Teilen im Hintergrund. Schließe Haven davon aus, damit das Teilen zuverlässig bleibt.';

  @override
  String get locationSettingsAndroidBackgroundRestrictedNote =>
      'Android schränkt die Akkunutzung von Haven im Hintergrund ein, daher kann das Teilen stoppen und startet dann möglicherweise nicht von selbst wieder. Du kannst das in den App-Einstellungen von Haven unter „Akku“ ändern.';

  @override
  String get locationSettingsIosBackgroundRefreshNote =>
      'Die Hintergrundaktualisierung ist für Haven deaktiviert, daher startet iOS Haven nach dem Schließen möglicherweise nicht wieder im Hintergrund.';

  @override
  String get locationSettingsIosLowPowerNote =>
      'Der Stromsparmodus ist aktiviert. Er pausiert die Hintergrundaktualisierung, daher startet iOS Haven möglicherweise nicht wieder im Hintergrund, bis der Stromsparmodus ausgeschaltet ist.';

  @override
  String get locationSettingsErrorSnack => 'Etwas ist schiefgelaufen';

  @override
  String get locationSettingsIntro =>
      'Haven teilt deinen Standort mit deinen Kreisen, solange die App geöffnet ist. Schalte das hier ein, und deine Kreise sehen ihn weiter, während Haven im Hintergrund läuft. Wenn du Haven wegwischst, schaltet das diese Einstellung nicht aus; das geht nur mit dem Schalter unten.';

  @override
  String get locationSettingsIntroAndroid =>
      'Das Teilen läuft weiter, wenn du Haven wegwischst. Nach einem normalen Neustart deines Telefons oder einem Update von Haven startet das Teilen von selbst wieder, wenn Haven deinen Standort immer verwenden darf (unter Android 10 oder älter, wenn Haven deinen Standort überhaupt verwenden darf). Wenn Haven das nicht darf oder wenn sich dein Telefon plötzlich ausgeschaltet hat oder abgestürzt ist, bleibt das Teilen gestoppt, und Haven zeigt eine Benachrichtigung, auf die du tippen kannst, um es fortzusetzen. Diese Benachrichtigung zeigt Haven für jeden Grund nur einmal, nicht jedes Mal. Wenn du Haven in Android mit „Beenden“ oder „Beenden erzwingen“ stoppst, bleibt das Teilen gestoppt, bis du Haven öffnest.';

  @override
  String get locationSettingsIntroAndroidNoUpdateResume =>
      'Das Teilen läuft weiter, wenn du Haven wegwischst. Nach einem normalen Neustart deines Telefons startet das Teilen von selbst wieder, wenn Haven deinen Standort immer verwenden darf. Wenn Haven das nicht darf, wenn Haven aktualisiert wird oder wenn sich dein Telefon plötzlich ausgeschaltet hat oder abgestürzt ist, bleibt das Teilen gestoppt, und Haven zeigt eine Benachrichtigung, auf die du tippen kannst, um es fortzusetzen. Diese Benachrichtigung zeigt Haven für jeden Grund nur einmal, nicht jedes Mal. Wenn du Haven in Android mit „Beenden“ oder „Beenden erzwingen“ stoppst, bleibt das Teilen gestoppt, bis du Haven öffnest.';

  @override
  String get locationSettingsIntroIos =>
      'Ist der Standortzugriff auf „Immer“ gesetzt, kann das Teilen von selbst wieder starten, nachdem Haven geschlossen wurde, auch wenn du dich nicht bewegt hast; iOS entscheidet, wann das geschieht, daher ist es nicht garantiert. iOS kann Haven aufwecken, nachdem du dich ein paar hundert Meter bewegt hast, und auch dann, wenn iOS Apps im Hintergrund aktualisiert. Wenn du Haven wegwischst, kann das Teilen trotzdem von selbst wieder starten, aber iOS wartet meist, bis du dich ein paar hundert Meter bewegt hast. Nach einem Neustart deines Telefons geschieht das erst, wenn du es auch entsperrt hast. Mit „Beim Verwenden der App“ stoppt das Teilen, wenn Haven geschlossen wird, und startet wieder, wenn du die App öffnest.';

  @override
  String get locationSettingsToggleTitle => 'Im Hintergrund teilen';

  @override
  String get locationSettingsToggleSubtitle =>
      'Weiter teilen, solange Haven im Hintergrund läuft';

  @override
  String get locationSettingsIosLimitedNote =>
      'Das Teilen läuft mit deiner aktuellen Berechtigung auch im Hintergrund weiter, und iOS zeigt dabei oben am Bildschirm seine blaue Standortleiste. Wird Haven geschlossen, stoppt das Teilen, bis du die App wieder öffnest. Ist für Haven in den Einstellungen „Immer“ gewählt, kann das Teilen von selbst wieder starten, nachdem Haven geschlossen wurde, auch wenn du dich nicht bewegt hast; iOS entscheidet, wann. Unter „Immer“ zeigt iOS statt der blauen Leiste möglicherweise seinen Standortpfeil in der Statusleiste.';

  @override
  String get locationSettingsResumeConsentNote =>
      'Das Teilen im Hintergrund ist aktiviert. Wenn es stoppt, zum Beispiel bei einem Neustart deines Telefons, startet Haven es erst wieder von selbst, wenn du dem aktualisierten Hinweis zum Teilen im Hintergrund zustimmst.';

  @override
  String get locationSettingsResumeConsentAction => 'Hinweis ansehen';

  @override
  String locationSettingsAndroidAllTimeNote(String optionLabel) {
    return 'Die Standortberechtigung von Haven ist nicht auf „$optionLabel“ gesetzt, daher startet das Teilen nach einem Neustart deines Telefons oder einem Update von Haven nicht von selbst wieder. Es bleibt dann gestoppt, bis du Haven öffnest. Haven erinnert dich nur beim ersten Mal mit einer Benachrichtigung daran.';
  }

  @override
  String get locationSettingsAndroidAllTimeAction => 'Berechtigung ändern';

  @override
  String get locationBackgroundAllTimeOptionFallback => 'Immer zulassen';

  @override
  String get locationSettingsAndroidHeader =>
      'Systemeinstellungen für Zuverlässigkeit';

  @override
  String get locationSettingsAndroidNotification =>
      'Haven benötigt eine dauerhafte Benachrichtigung, damit Android den Hintergrunddienst am Leben hält. Falls du die Benachrichtigungsberechtigung verweigert hast, öffne die Einstellungen und erlaube Benachrichtigungen für Haven.';

  @override
  String get locationSettingsAndroidBattery =>
      'Für zuverlässiges Teilen im Hintergrund schließe Haven außerdem von der Akkuoptimierung aus. Gehe zu Einstellungen → Apps → Haven → Akku → Uneingeschränkt.';

  @override
  String get locationSettingsAndroidVendors =>
      'Entferne auf Samsung-Geräten Haven aus den „Ruhenden Apps“ (Gerätewartung → Akku → Nutzungsbeschränkungen im Hintergrund). Aktiviere auf Xiaomi den Autostart für Haven.';

  @override
  String get locationSettingsIosGuidance =>
      'Solange das Teilen im Hintergrund aktiviert ist, hält Haven eine Standortsitzung aufrecht, damit deine Kreise dich weiterhin sehen.';

  @override
  String get locationSettingsIosIndicatorArrow =>
      'iOS zeigt seinen Standortpfeil in der Statusleiste, solange Haven deinen Standort verwendet, und lässt denselben Pfeil danach noch eine Weile neben Haven unter „Ortungsdienste“ stehen.';

  @override
  String get locationSettingsIosIndicatorBar =>
      'Mit deiner Berechtigung „Immer“ zeigt iOS oben am Bildschirm seine blaue Standortleiste, solange Haven deinen Standort verwendet.';

  @override
  String get locationDisclosureTitle => 'Deinen Standort teilen';

  @override
  String get locationDisclosureWhy =>
      'Haven zeigt deinen Live-Standort den Personen in den Kreisen, die du auswählst, und zeigt dir ihren Standort auf der Karte. Dafür benötigt Haven die Berechtigung, den genauen Standort deines Geräts zu verwenden.';

  @override
  String get locationDisclosureHow =>
      'Dein Standort wird auf deinem Gerät Ende-zu-Ende-verschlüsselt, sodass nur die Mitglieder der Kreise, die du auswählst, ihn lesen können – Haven nicht. Haven hat keine eigenen Server: Deine verschlüsselten Aktualisierungen laufen über unabhängige Relays, die andere Leute betreiben. Diese Relays sehen deine Netzwerkadresse, aber nie, wo du bist. Um die Karte zu zeichnen, fragt Haven bei Stadia Maps die Gebiete rund um dich und deinen Kreis ab. Stadia Maps erfährt dadurch ungefähr, wo das ist, aber nie deinen Namen, deinen Schlüssel oder wer in deinen Kreisen ist. Stadia Maps gibt an, personenbezogene Daten weder zu verkaufen noch zu tauschen, keine Cookies auf deinem Gerät zu setzen und Server-Protokolle etwa zwei Wochen lang aufzubewahren – die eigene Richtlinie des Anbieters, auf die Haven keinen Einfluss hat.';

  @override
  String get locationDisclosureSharing =>
      'Solange Haven geöffnet ist und du in einem Kreis bist, wird dein Standort automatisch alle paar Minuten gesendet. Pausieren ist nicht möglich. Um das Teilen mit einem Kreis zu beenden, verlasse ihn.';

  @override
  String get locationDisclosureBackgroundAndroid =>
      'Diese App nutzt Standortdaten, um das Teilen mit deinen Kreisen zu ermöglichen, auch wenn die App geschlossen ist oder nicht verwendet wird.';

  @override
  String get locationDisclosureBackgroundIos =>
      'Diese App nutzt Standortdaten, um das Teilen mit deinen Kreisen zu ermöglichen, auch wenn Haven im Hintergrund läuft und du die App gerade nicht benutzt. Ist der Standortzugriff auf „Immer“ gesetzt, kann das Teilen von selbst wieder starten, nachdem Haven geschlossen wurde, auch wenn du dich nicht bewegt hast; iOS entscheidet, wann das geschieht, daher ist es nicht garantiert. iOS kann Haven aufwecken, nachdem du dich ein paar hundert Meter bewegt hast, und auch dann, wenn iOS Apps im Hintergrund aktualisiert. Wenn du Haven wegwischst, kann das Teilen trotzdem von selbst wieder starten, aber iOS wartet meist, bis du dich ein paar hundert Meter bewegt hast. Nach einem Neustart geschieht das erst, wenn du dein Telefon auch entsperrt hast. Mit „Beim Verwenden der App“ stoppt das Teilen, wenn Haven geschlossen wird, und bleibt gestoppt, bis du die App wieder öffnest.';

  @override
  String get locationDisclosureManage =>
      'Du kannst das Teilen im Hintergrund jederzeit unter Einstellungen → Standort ausschalten.';

  @override
  String get locationDisclosureAgree => 'Zustimmen';

  @override
  String get locationDisclosureNotNow => 'Jetzt nicht';

  @override
  String get locationDisclosureUpdateLead =>
      'Das Teilen im Hintergrund hat sich geändert, seit du es eingeschaltet hast. Wurde das Teilen gestoppt, zum Beispiel durch einen Neustart deines Telefons, kann Haven es jetzt in den unten beschriebenen Fällen von selbst wieder starten. Wählst du „Jetzt nicht“, läuft das Teilen im Hintergrund weiter wie bisher; wurde es aber gestoppt, bleibt es gestoppt, bis du Haven öffnest.';

  @override
  String locationBackgroundAllTimeStep(String optionLabel) {
    return 'Setze als Nächstes auf dem Bildschirm, den Android öffnet, die Standortberechtigung von Haven auf „$optionLabel“, damit das Teilen nach einem Neustart deines Telefons und unter Android 14 oder neuer auch nach einem Update von Haven von selbst wieder starten kann. Wenn du das nicht tust, läuft das Teilen weiter, bis dein Telefon neu startet oder Haven aktualisiert wird, und bleibt danach gestoppt, bis du Haven öffnest.';
  }

  @override
  String get fgsNotificationSharing =>
      'Haven sendet und empfängt Aktualisierungen zu Standorten und Kreisen';

  @override
  String get androidResumeNoticeTitle => 'Standort wird nicht mehr geteilt';

  @override
  String get androidResumeNoticeBody =>
      'Tippe, um Haven zu öffnen und deinen Standort wieder mit deinen Kreisen zu teilen.';

  @override
  String get androidResumeNoticeChannelName => 'Erinnerungen zum Teilen';

  @override
  String get fgsNotificationPaused =>
      'Haven ist angehalten – öffne die App, um das Teilen fortzusetzen';

  @override
  String get fgsNotificationOpen => 'Haven ist geöffnet';

  @override
  String get fgsChannelName => 'Standortfreigabe';

  @override
  String get fgsChannelDescription =>
      'Haven teilt deinen verschlüsselten Standort weiterhin, während die App im Hintergrund läuft.';

  @override
  String get mapStyleTitle => 'Kartenstil';

  @override
  String get mapStyleMinimalTitle => 'Minimal';

  @override
  String get mapStyleMinimalSubtitle =>
      'Ruhige, detailarme Fläche, die deinem hellen oder dunklen Design folgt';

  @override
  String get mapStyleDetailedTitle => 'Detailliert';

  @override
  String get mapStyleDetailedSubtitle =>
      'Straßen, Beschriftungen und Orte in voller Farbe';

  @override
  String get mapStyleOutdoorsTitle => 'Outdoor';

  @override
  String get mapStyleOutdoorsSubtitle =>
      'Schattiertes Gelände mit Wegen und Parks';

  @override
  String get mapStylePreviewHeader => 'Vorschau';

  @override
  String get mapStylePreviewCity => 'Stadt';

  @override
  String get mapStylePreviewNature => 'Natur';

  @override
  String mapStylePreviewSemantics(String scene, String style) {
    return 'Kartenvorschau ($scene): $style';
  }

  @override
  String get aboutTitle => 'Über';

  @override
  String get aboutHeroName => 'Haven';

  @override
  String get aboutHeroTagline =>
      'Privates und zensurresistentes Teilen des Standorts.';

  @override
  String get aboutLicensesTitle => 'Open-Source-Lizenzen';

  @override
  String get aboutLicensesLegalese => '© 2026 Haven · MIT License';

  @override
  String get aboutReportMapIssue => 'Kartenproblem melden';

  @override
  String get aboutSupportOsm => 'OpenStreetMap unterstützen';

  @override
  String get aboutMapAttribution =>
      '© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\nKartendaten lizenziert unter ODbL';

  @override
  String get aboutLinkOpenError => 'Link konnte nicht geöffnet werden';

  @override
  String get aboutFooterLicense => 'Lizenziert unter der MIT License';

  @override
  String aboutFooterVersion(String version) {
    return 'Version $version';
  }

  @override
  String get relaySettingsBackendCaption =>
      'Haven hat keinen eigenen Server. Deine verschlüsselten Aktualisierungen laufen über unabhängige Server, Relays genannt, die deinen Standort und deine Nachrichten nicht lesen können.';

  @override
  String get commonClearAll => 'Alle löschen';

  @override
  String commonMemberCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString Mitglieder',
      one: '1 Mitglied',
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
  String get circlesTitle => 'Kreise';

  @override
  String get circlesRefreshTooltip => 'Kreise aktualisieren';

  @override
  String get circlesRequiresIdentity =>
      'Zum Erstellen eines Kreises muss zuerst eine Identität eingerichtet werden';

  @override
  String get circlesCreateCta => 'Kreis erstellen';

  @override
  String get circlesYourCircles => 'Deine Kreise';

  @override
  String get circlesEmptyTitle => 'Noch keine Kreise';

  @override
  String get circlesEmptyMessage =>
      'Erstelle einen Kreis, um deinen Standort mit vertrauten Freunden und Familie zu teilen.';

  @override
  String get circlesSheetEmptyMessage =>
      'Erstelle einen Kreis, um deinen Standort mit vertrauten Kontakten zu teilen.';

  @override
  String get circlesLoadError => 'Kreise konnten nicht geladen werden';

  @override
  String get circlesSelectToView =>
      'Wähle einen Kreis aus, um die Mitglieder anzuzeigen';

  @override
  String get circlesNoMembers => 'Keine Mitglieder in diesem Kreis';

  @override
  String get createCircleTitle => 'Mitglieder hinzufügen';

  @override
  String createCircleSelectedCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'Ausgewählt ($countString)';
  }

  @override
  String get createCircleEmptyTitle => 'Kreismitglieder hinzufügen';

  @override
  String get createCircleEmptyMessage =>
      'Suche nach öffentlichem Schlüssel oder scanne den QR-Code, um Mitglieder hinzuzufügen.';

  @override
  String get createCircleNoValidMembers =>
      'Keine gültigen Mitglieder zum Einladen';

  @override
  String get createCircleNoIdInQr =>
      'Kein gültiger öffentlicher Schlüssel im QR-Code gefunden';

  @override
  String get memberLookupNotFound =>
      'Für diesen öffentlichen Schlüssel wurde noch kein Haven-Konto gefunden. Falls die Person Haven gerade erst eingerichtet hat, versuche es in einer Minute erneut.';

  @override
  String get memberLookupIncomplete =>
      'Die Überprüfung dieses öffentlichen Schlüssels konnte nicht abgeschlossen werden. Prüfe deine Verbindung und versuche es erneut.';

  @override
  String get createCircleSomethingWentWrong => 'Etwas ist schiefgelaufen';

  @override
  String get nameCircleTitle => 'Benenne deinen Kreis';

  @override
  String nameCircleMembersToInvite(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString Mitglieder werden eingeladen',
      one: '1 Mitglied wird eingeladen',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleNameLabel => 'Kreisname';

  @override
  String get nameCircleNameHint => 'z. B. Familie, enge Freunde';

  @override
  String get nameCircleNameEmptyError => 'Bitte gib einen Kreisnamen ein';

  @override
  String get nameCircleNameTooLongError =>
      'Der Name darf höchstens 50 Zeichen lang sein';

  @override
  String get nameCircleSharingInfo =>
      'Alle in diesem Kreis können den Standort sowie den öffentlichen Namen und das Foto der anderen sehen. Dein Name und dein Foto sind im Nostr-Netzwerk öffentlich und nicht auf diesen Kreis beschränkt. Dieser Kreis bleibt von allen anderen, in denen du bist, getrennt, sodass seine Mitglieder deine anderen Kreise oder deren Mitglieder nicht sehen können.';

  @override
  String get nameCircleCreateCta => 'Kreis erstellen';

  @override
  String get nameCircleStageCreatingGroup => 'Sichere Gruppe wird erstellt …';

  @override
  String get nameCircleStageComplete => 'Fertig!';

  @override
  String nameCircleProgressSemantics(String stage) {
    return 'Erstellungsfortschritt: $stage';
  }

  @override
  String nameCirclePercentComplete(int percent) {
    final intl.NumberFormat percentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String percentString = percentNumberFormat.format(percent);

    return '$percentString Prozent abgeschlossen';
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
          'Kreis „$name“ erstellt. Bisher $sentString von $totalString Einladungen gesendet. Haven versucht weiterhin, die übrigen zu senden, solange die App geöffnet ist, und auch im Hintergrund, wenn Haven das Teilen von selbst wieder starten darf. Haven tut das bis zu vier Tage lang. Ist jemand bis dahin nicht beigetreten, entferne die Person und füge sie erneut hinzu.',
      one:
          'Kreis „$name“ erstellt. Bisher $sentString von 1 Einladung gesendet. Haven versucht weiterhin, sie zu senden, solange die App geöffnet ist, und auch im Hintergrund, wenn Haven das Teilen von selbst wieder starten darf. Haven tut das bis zu vier Tage lang. Ist die Person bis dahin nicht beigetreten, entferne sie und füge sie erneut hinzu.',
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
      other: 'Kreis „$name“ erstellt! $countString Einladungen gesendet.',
      one: 'Kreis „$name“ erstellt! 1 Einladung gesendet.',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleIdentityError =>
      'Identitätsfehler. Bitte überprüfe deine Identitätseinrichtung.';

  @override
  String get nameCircleCreateError =>
      'Kreis konnte nicht erstellt werden. Bitte versuche es erneut.';

  @override
  String nameCircleRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'Du kannst gleichzeitig in höchstens $limitString Kreisen sein. Verlasse einen Kreis, um Platz für einen neuen zu schaffen.';
  }

  @override
  String get circleCreateRefusedNoLocationRelay =>
      'Haven kann diesen Kreis nicht erstellen: Alle Relays, die Haven für Kreise nutzt, stehen auf deinen eigenen Relay-Listen oder standen früher dort, deshalb kann keines davon den Kreis übertragen.';

  @override
  String get circleCreateRefusedCircleFull =>
      'Ein neuer Kreis kann nicht mit allen starten, die du ausgewählt hast. Es wurde nichts gesendet und kein Kreis erstellt. Vielleicht hilft es, mit weniger Personen zu starten.';

  @override
  String get circleCreateRefusedCircleFullOne =>
      'Ein neuer Kreis kann nicht mit dieser Person starten. Es wurde nichts gesendet und kein Kreis erstellt.';

  @override
  String addMemberTitle(String circleName) {
    return 'Zu $circleName hinzufügen';
  }

  @override
  String get addMemberInfo =>
      'Sobald die Person annimmt, sieht sie ab diesem Zeitpunkt die Standorte aller, nie aber etwas, das vor ihrem Beitritt gesendet wurde. Sie sieht außerdem die öffentlichen Schlüssel aller, die bereits in diesem Kreis sind.';

  @override
  String get addMemberAlreadyInCircle => 'Bereits in diesem Kreis';

  @override
  String addMemberSendInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Einladungen senden',
      one: 'Einladung senden',
    );
    return '$_temp0';
  }

  @override
  String addMemberSendingInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Einladungen werden gesendet …',
      one: 'Einladung wird gesendet …',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentToCircle(int count, String circleName) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Einladungen an $circleName gesendet',
      one: 'Einladung an $circleName gesendet',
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
          'Bisher $sentString von $totalString Einladungen für $circleName gesendet. Haven versucht weiterhin, die übrigen zu senden, solange die App geöffnet ist, und auch im Hintergrund, wenn Haven das Teilen von selbst wieder starten darf. Haven tut das bis zu vier Tage lang. Ist jemand bis dahin nicht beigetreten, entferne die Person und füge sie erneut hinzu.',
      one:
          'Bisher $sentString von 1 Einladung für $circleName gesendet. Haven versucht weiterhin, sie zu senden, solange die App geöffnet ist, und auch im Hintergrund, wenn Haven das Teilen von selbst wieder starten darf. Haven tut das bis zu vier Tage lang. Ist die Person bis dahin nicht beigetreten, entferne sie und füge sie erneut hinzu.',
    );
    return '$_temp0';
  }

  @override
  String addMemberReinviteNeeded(String circleName) {
    return 'Haven kann die Einladung für $circleName nicht senden. Entferne die Person und füge sie erneut hinzu.';
  }

  @override
  String get memberCannotReceiveInvitations =>
      'Haven kann nicht alle Personen einladen, die du ausgewählt hast, weil es nicht herausfinden konnte, wohin mindestens eine ihrer Einladungen gesendet werden soll. Bitte die ausgewählten Personen darum zu prüfen, ob ihre App Einladungen empfangen kann, und versuche es dann erneut.';

  @override
  String get addMemberCircleFull =>
      'In diesem Kreis ist kein Platz für diese Person, deshalb wurde niemand hinzugefügt.';

  @override
  String get addMemberCircleFullSeveral =>
      'Dieser Kreis kann nicht alle aufnehmen, die du ausgewählt hast, deshalb wurde niemand hinzugefügt. Für weniger Personen ist möglicherweise Platz.';

  @override
  String get missedInvitationsShowWho => 'Personen anzeigen';

  @override
  String missedInvitationsTitle(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Einladungen nicht gesendet',
      one: 'Einladung nicht gesendet',
    );
    return '$_temp0';
  }

  @override
  String get addMemberError =>
      'Mitglied konnte nicht hinzugefügt werden. Bitte versuche es erneut.';

  @override
  String get qrScannerTitle => 'QR-Code scannen';

  @override
  String get qrScannerToggleFlash => 'Blitz umschalten';

  @override
  String get qrScannerSwitchCamera => 'Kamera wechseln';

  @override
  String get qrScannerInstruction =>
      'Positioniere den QR-Code innerhalb des Rahmens';

  @override
  String get qrScannerScanning => 'Wird gescannt …';

  @override
  String get qrScannerCameraDenied =>
      'Haven benötigt Zugriff auf die Kamera, um einen QR-Code zu scannen. Du kannst ihn in den Einstellungen erlauben.';

  @override
  String get qrScannerCameraUnavailable =>
      'Die Kamera ist gerade nicht verfügbar.';

  @override
  String get circleMemberNoRecentLocation => 'Kein aktueller Standort';

  @override
  String get circleMemberRemoveTooltip => 'Aus Kreis entfernen';

  @override
  String circleMemberRemoveDialogTitle(String name) {
    return '$name entfernen?';
  }

  @override
  String get circleMemberRemoveDialogBody =>
      'Sobald der Rest des Kreises nachgezogen ist, kann diese Person nichts Neues mehr aus diesem Kreis lesen. Das dauert meist wenige Minuten und länger, wenn jemand zu diesem Zeitpunkt offline war. Was sie schon bekommen hat, bleibt auf ihrem Handy. Rückgängig machen lässt sich das nur mit einer neuen Einladung.';

  @override
  String get circleMemberRemoveConfirm => 'Entfernen';

  @override
  String circleMemberRemoveInProgress(String name) {
    return '$name wird entfernt …';
  }

  @override
  String circleMemberRemoveSuccess(String name) {
    return '$name aus dem Kreis entfernt';
  }

  @override
  String circleMemberRemoveError(String name) {
    return '$name konnte nicht entfernt werden. Es hat sich nichts geändert – prüfe deine Verbindung und versuche es erneut.';
  }

  @override
  String circleMemberRemoveAwaitingAnnouncement(String name) {
    return 'Die Entfernung von $name läuft noch: Haven wartet auf die Relays. Bis sie abgeschlossen ist, wird mit diesem Kreis nichts geteilt.';
  }

  @override
  String get circleMemberAdmin => 'Admin';

  @override
  String get circleMemberHintNoLocation => 'kein Standort verfügbar';

  @override
  String get circleMemberHintMember => 'Mitglied';

  @override
  String get circleMemberHintTapToCenter =>
      'tippen, um die Karte auf ihren Standort zu zentrieren';

  @override
  String get pendingMemberRetryTooltip => 'Überprüfung wiederholen';

  @override
  String get pendingMemberRemoveTooltip => 'Aus Liste entfernen';

  @override
  String get pendingMemberValidating => 'Wird überprüft';

  @override
  String get pendingMemberValid => 'Gültig';

  @override
  String get pendingMemberWarning => 'Warnung';

  @override
  String get pendingMemberCheckingAvailability =>
      'Verfügbarkeit wird geprüft …';

  @override
  String get pendingMemberReadyToInvite => 'Bereit zum Einladen';

  @override
  String get pendingMemberNeedsUpdate => 'Muss Haven aktualisieren oder öffnen';

  @override
  String get memberKeyPackageStale =>
      'Haven kann diese Person gerade nicht einladen. Bitte sie, Haven zu öffnen, und versuche es dann erneut.';

  @override
  String get memberSearchHint => 'Öffentlichen Schlüssel eingeben …';

  @override
  String get memberSearchPasteTooltip => 'Aus Zwischenablage einfügen';

  @override
  String get memberSearchAddTooltip => 'Mitglied hinzufügen';

  @override
  String get memberSearchScanTooltip => 'QR-Code scannen';

  @override
  String get memberSearchHelper =>
      'Bitte deine Kontakte um ihren öffentlichen Schlüssel oder QR-Code';

  @override
  String get memberSearchNoValidId =>
      'Kein gültiger öffentlicher Schlüssel gefunden';

  @override
  String get memberSearchAlreadyAdded => 'Mitglied bereits hinzugefügt';

  @override
  String get memberPickerSectionRoster => 'Mitglieder deiner Kreise';

  @override
  String get memberPickerTierRoster => 'Mitglied deiner Kreise';

  @override
  String get memberPickerNoMatches => 'Keine Treffer in deinen Kreisen';

  @override
  String get memberPickerLoading =>
      'Die Mitgliederliste deiner Kreise wird geladen';

  @override
  String get memberPickerDirectoryUnavailable =>
      'Die Mitgliederliste deiner Kreise konnte gerade nicht geladen werden';

  @override
  String memberPickerMatchesAnnouncement(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'Treffer: $countString';
  }

  @override
  String get memberPickerReasonSelf =>
      'Das ist dein eigener öffentlicher Schlüssel';

  @override
  String get memberPickerReadPublicKey => 'Öffentlichen Schlüssel vorlesen';

  @override
  String get memberPickerSectionRecent => 'Kürzlich in deinen Kreisen';

  @override
  String get memberPickerTierRecent => 'Kürzlich in deinen Kreisen';

  @override
  String get memberPickerNicknameNote =>
      'Dein Spitzname für diese Person, nicht ihr öffentlicher Name';

  @override
  String memberPickerCollisionCircleLabel(String circleName) {
    return 'Kreis: $circleName';
  }

  @override
  String get memberPickerStrangerLookingUp =>
      'Veröffentlichtes Profil wird gesucht …';

  @override
  String get memberPickerStrangerNotFound =>
      'Kein veröffentlichter Name gefunden';

  @override
  String memberPickerStrangerFoundAnnouncement(String name) {
    return 'Veröffentlichter Name: $name';
  }

  @override
  String selectedMembersMore(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '+$countString weitere';
  }

  @override
  String get invitationCardHeading => 'Kreiseinladung';

  @override
  String invitationCardSemantics(String inviter) {
    return 'Einladung, einem Kreis beizutreten, gesendet von $inviter';
  }

  @override
  String invitationCardInvitedBySemantics(String inviter) {
    return 'Eingeladen vom öffentlichen Schlüssel $inviter';
  }

  @override
  String invitationCardInvitedBy(String inviter) {
    return 'Eingeladen von: $inviter';
  }

  @override
  String get invitationCardNicknameNote =>
      'Dein Spitzname für diese Person, nicht ihr öffentlicher Name';

  @override
  String get invitationCardJustNow => 'Gerade eben';

  @override
  String invitationCardDaysAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'vor ${countString}d';
  }

  @override
  String invitationCardHoursAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'vor ${countString}h';
  }

  @override
  String invitationCardMinutesAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'vor ${countString}m';
  }

  @override
  String get invitationCardDecline => 'Ablehnen';

  @override
  String get invitationCardAccept => 'Annehmen';

  @override
  String get invitationAcceptedSnack => 'Einladung angenommen';

  @override
  String get invitationDeclinedSnack => 'Einladung abgelehnt';

  @override
  String get invitationAcceptError =>
      'Einladung konnte nicht angenommen werden. Bitte versuche es erneut.';

  @override
  String invitationNeedsNewInviteError(String name) {
    return 'Diese Einladung kann nicht mehr verwendet werden. Bitte $name, dich erneut einzuladen. Eventuell muss die Person zuerst Haven aktualisieren.';
  }

  @override
  String get rejoinDialogTitle => 'Diesem Kreis erneut beitreten?';

  @override
  String rejoinDialogBody(String inviterName, String circleName) {
    return 'Du wurdest von $inviterName in „$circleName“ eingeladen, und dieser Kreis ist schon auf diesem Telefon. Das kann passieren, wenn du aus dem Kreis entfernt und wieder eingeladen wurdest. Wenn du erneut beitrittst, wird die Kopie des Kreises auf diesem Telefon ersetzt. Mit „Ablehnen“ endet diese Einladung endgültig; mit „Abbrechen“ bleibt sie für später erhalten.';
  }

  @override
  String rejoinDialogBodyUnnamed(String circleName) {
    return 'Du wurdest in „$circleName“ eingeladen, und dieser Kreis ist schon auf diesem Telefon. Das kann passieren, wenn du aus dem Kreis entfernt und wieder eingeladen wurdest. Wenn du erneut beitrittst, wird die Kopie des Kreises auf diesem Telefon ersetzt. Mit „Ablehnen“ endet diese Einladung endgültig; mit „Abbrechen“ bleibt sie für später erhalten.';
  }

  @override
  String get rejoinDialogConfirm => 'Erneut beitreten';

  @override
  String invitationRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'Du kannst gleichzeitig in höchstens $limitString Kreisen sein. Verlasse einen Kreis, dann kannst du diese Einladung annehmen.';
  }

  @override
  String get invitationOwnChangeUnresolvedError =>
      'Diese Einladung kann noch nicht angenommen werden. Eine Änderung, die dieses Telefon am Kreis vorgenommen hat, wartet noch darauf, dass ein Relay sie bestätigt. Deine Einladung bleibt erhalten. Du kannst sie später annehmen.';

  @override
  String get invitationDeclineError =>
      'Einladung konnte nicht abgelehnt werden. Bitte versuche es erneut.';

  @override
  String get circleSelectorLabel => 'Kreisauswahl';

  @override
  String get circleSelectorPlaceholder => 'Wähle einen Kreis';

  @override
  String get circleSelectorNewCircle => 'Neuer Kreis';

  @override
  String get circleSelectorLoadError => 'Kreise konnten nicht geladen werden';

  @override
  String get circleSelectorStillLoading => 'Wird noch geladen …';

  @override
  String get circleSelectorExpandedAnnouncement => 'Kreisliste ausgeklappt';

  @override
  String get circleSelectorCollapsedAnnouncement => 'Kreisliste eingeklappt';

  @override
  String get circleDetailsButtonTooltip => 'Kreisdetails';

  @override
  String get circleDetailsTitle => 'Kreisdetails';

  @override
  String circleDetailsMembersWithEpoch(String members, int epoch) {
    final intl.NumberFormat epochNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String epochString = epochNumberFormat.format(epoch);

    return '$members · Epoche $epochString';
  }

  @override
  String circleDetailsMetaWithExpiry(String meta, String expiry) {
    return '$meta · Verfall nach $expiry';
  }

  @override
  String circleDetailsExpiryMinutesShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString Min.',
      one: '$countString Min.',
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
      other: '$countString Sek.',
      one: '$countString Sek.',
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
      other: 'etwa $countString Minuten',
      one: 'etwa $countString Minute',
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
      other: '$countString Sekunden',
      one: '$countString Sekunde',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySemantics(String meta, String expiry) {
    return '$meta. Haven bittet die Relays, die Standortnachrichten, die du an diesen Kreis sendest, nach $expiry zu verwerfen.';
  }

  @override
  String get circleDetailsRelaysHeading => 'Relays für diesen Kreis';

  @override
  String get circleDetailsNoRelays => '(keine erfasst)';

  @override
  String get circleDetailsRelaysNote =>
      'Über diese Relays laufen die verschlüsselten Aktualisierungen dieses Kreises. Sie wurden beim Erstellen festgelegt und lassen sich in Haven noch nicht ändern; Änderungen an deiner Relay-Liste wirken sich nicht auf sie aus.';

  @override
  String get circleDetailsAddMember => 'Mitglied hinzufügen';

  @override
  String get circleDetailsLeaveCircle => 'Kreis verlassen';

  @override
  String get circleDetailsLeavingInProgress => 'Kreis wird verlassen …';

  @override
  String get leaveCircleDialogTitle => 'Kreis verlassen';

  @override
  String get leaveCircleDialogBody =>
      'Diesen Kreis verlassen? Du sendest seinen Mitgliedern dann keinen Standort mehr und siehst ihren auch nicht mehr. Der zuletzt gesendete Standort bleibt bis zu einem Tag lang auf ihren Handys. Das lässt sich nicht rückgängig machen: Für eine Rückkehr bräuchtest du eine neue Einladung.';

  @override
  String get leaveDisbandedCircleDialogBody =>
      'Dieser Kreis wurde beendet, daher wird mit ihm nichts mehr geteilt. Beim Verlassen wird er von diesem Telefon entfernt.';

  @override
  String get leaveRemovedCircleDialogBody =>
      'Du bist nicht mehr in diesem Kreis, daher wird nichts mit ihm geteilt. Durch das Verlassen wird er von diesem Telefon entfernt.';

  @override
  String get leaveCircleDialogAdminNote =>
      'Du bist Admin dieses Kreises. Bevor du ihn verlässt, versucht Haven, ein anderes Mitglied zum Admin zu machen, damit der Kreis weiter funktioniert.';

  @override
  String get leaveCircleConfirm => 'Verlassen';

  @override
  String get leaveCircleIdentityUnavailable => 'Identität nicht verfügbar';

  @override
  String get leaveCircleSuccess => 'Kreis erfolgreich verlassen';

  @override
  String get leaveCircleError => 'Kreis konnte nicht verlassen werden';

  @override
  String get legacyCircleRecreateCta => 'Kreis neu erstellen';

  @override
  String get storageResetTitle => 'Haven wurde aktualisiert';

  @override
  String get storageResetKept =>
      'Deine Identität ist unverändert, und das öffentliche Profil, das du bereits veröffentlicht hast, bleibt, wie es ist.';

  @override
  String get storageResetLost =>
      'Für den Wechsel zu Havens neuer Verschlüsselungs-Engine wurden die Kreise entfernt, die vor diesem Update erstellt wurden. Erstelle sie neu und lade ihre Mitglieder erneut ein. Auch die Spitznamen, die du anderen vor diesem Update gegeben hast, und Profiländerungen, deren Speichern bis dahin noch nicht abgeschlossen war, wurden entfernt.';

  @override
  String get storageResetRelays =>
      'Dieses Update hat deine Relay-Einstellungen auf Havens Standardwerte zurückgesetzt. Sie werden erst veröffentlicht, wenn du fortfährst oder aus den Relay-Einstellungen zurückkehrst – du kannst also zuerst deine eigenen Relays hinzufügen.';

  @override
  String get storageResetContinue => 'Fortfahren';

  @override
  String get storageResetOpenRelaySettings => 'Relay-Einstellungen';

  @override
  String get storageResetAcknowledgeFailed =>
      'Haven konnte deine Antwort nicht speichern. Solange sie nicht gespeichert ist, veröffentlicht Haven weder deine Relay-Einstellungen noch deinen Einladungsschlüssel, daher kann dich noch niemand einladen. Versuche es erneut – sonst fragt Haven beim nächsten Öffnen noch einmal.';

  @override
  String get circlesPanelCollapsedAnnouncement => 'Kreis-Panel eingeklappt';

  @override
  String get circlesPanelExpandedAnnouncement => 'Kreis-Panel ausgeklappt';

  @override
  String get circlesPanelSlightlyOpenAnnouncement =>
      'Kreis-Panel leicht geöffnet';

  @override
  String get circlesPanelHalfOpenAnnouncement => 'Kreis-Panel halb geöffnet';

  @override
  String get circleMemberAnnouncementSelf => 'du';

  @override
  String get circleMemberAnnouncementFallback => 'Mitglied';

  @override
  String get invitationsRefreshTooltip => 'Einladungen aktualisieren';

  @override
  String get invitationsLoadError => 'Einladungen konnten nicht geladen werden';

  @override
  String invitationsNoticeRefused(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '$countString Posteingangs-Relays haben Haven deine Einladungen nicht lesen lassen, daher erreicht dich eine Einladung, die nur dorthin gesendet wurde, nicht. Entferne sie in den Relay-Einstellungen oder füge ein weiteres Relay hinzu.',
      one:
          '1 Posteingangs-Relay hat Haven deine Einladungen nicht lesen lassen, daher erreicht dich eine Einladung, die nur dorthin gesendet wurde, nicht. Entferne es in den Relay-Einstellungen oder füge ein weiteres Relay hinzu.',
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
          '$countString Einladungen sind eingegangen, konnten aber nicht auf diesem Gerät gespeichert werden.',
      one:
          'Eine Einladung ist eingegangen, konnte aber nicht auf diesem Gerät gespeichert werden.',
    );
    return '$_temp0';
  }

  @override
  String get invitationsNoticeOffline =>
      'Haven konnte deine Posteingangs-Relays nicht erreichen, daher können neue Einladungen noch nicht angezeigt werden.';

  @override
  String get invitationsNoticeIncomplete =>
      'Haven konnte nicht alle deine Posteingangs-Relays vollständig prüfen, daher werden einige Einladungen möglicherweise noch nicht angezeigt.';

  @override
  String get invitationsNoticeOpenRelaySettings => 'Relay-Einstellungen';

  @override
  String get invitationsEmptyTitle => 'Keine Einladungen';

  @override
  String get invitationsEmptyMessage =>
      'Wenn dich jemand zu einem Kreis einlädt, erscheint die Einladung hier.';

  @override
  String get refreshRingSemanticNoInbox =>
      'Kein Posteingang konfiguriert, öffnet die Relay-Einstellungen';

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
      other: '$checkedString von $totalString Relays geprüft',
      one: '$checkedString von 1 Relay geprüft',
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
      other: 'Einladungen auf allen $totalString Relays geprüft',
      one: 'Einladungen auf dem Relay geprüft',
    );
    return '$_temp0';
  }

  @override
  String get refreshRingSemanticInboxNone =>
      'Einladungen konnten auf keinem Relay geprüft werden';

  @override
  String refreshRingSemanticInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Einladungen auf $okString von $totalString Relays geprüft';
  }

  @override
  String get refreshRingAnnouncementChecking => 'Relays werden geprüft';

  @override
  String get refreshRingAnnouncementInboxAll =>
      'Einladungen auf allen Relays geprüft';

  @override
  String refreshRingAnnouncementInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Einladungen auf $okString von $totalString Relays geprüft';
  }

  @override
  String get refreshRingAnnouncementInboxNone =>
      'Einladungen konnten auf keinem Relay geprüft werden';

  @override
  String get refreshRingAnnouncementNoInbox => 'Kein Posteingang konfiguriert';

  @override
  String get identityTitle => 'Identität';

  @override
  String get identityLoadError =>
      'Beim Laden deiner Identität ist etwas schiefgelaufen. Bitte versuche es erneut.';

  @override
  String get identityMissingTitle => 'Keine Identität';

  @override
  String get identityMissingMessage =>
      'Deine Identität ist verloren. Richte eine neue ein, um Haven weiter zu nutzen.';

  @override
  String get identitySetUpCta => 'Identität einrichten';

  @override
  String get identityUnreadableTitle => 'Identität noch nicht verfügbar';

  @override
  String get identityUnreadableMessage =>
      'Haven kann deine Identität auf diesem Telefon gerade nicht lesen. Das heißt nicht, dass sie weg ist: Haven versucht es weiter und zeigt sie hier an, sobald sie gelesen werden kann.';

  @override
  String get identityPublicKeyQrTitle => 'QR-Code des öffentlichen Schlüssels';

  @override
  String get identityPublicKeyQrSubtitle =>
      'So laden andere dich zu Kreisen ein';

  @override
  String get identityAdvancedTitle => 'Erweitert';

  @override
  String get identityAdvancedSubtitle =>
      'Öffentlicher Schlüssel, geheimer Schlüssel, Löschen';

  @override
  String get profileIsPublicNoticeTitle => 'Profil ist öffentlich';

  @override
  String get profileIsPublicNoticeBody =>
      'Dein Anzeigename und dein Foto sind für jeden im Nostr-Netzwerk sichtbar, nicht nur für Mitglieder deiner Kreise. Mach nur das öffentlich, womit du dich wohlfühlst.';

  @override
  String get identityAdvancedExportError =>
      'Der geheime Schlüssel konnte nicht exportiert werden. Bitte versuche es erneut.';

  @override
  String get identityAdvancedDeleteTitle => 'Identität löschen?';

  @override
  String get identityAdvancedDeleteBody =>
      'Dadurch werden deine Identität und alle Kreisdaten von diesem Handy gelöscht. Alles, was bereits unter dieser Identität veröffentlicht wurde, bleibt dort, wo es ist: dein Name und deine Schlüssel auf den Relays, die sie haben, dein Foto auf jedem Bild-Host, auf den es hochgeladen wurde. Stelle sicher, dass du deinen geheimen Schlüssel gesichert hast, falls du die Identität später wiederherstellen möchtest.';

  @override
  String get identityAdvancedDeleteConfirm => 'Löschen';

  @override
  String get identityAdvancedDeletedSnack => 'Identität gelöscht';

  @override
  String get identityAdvancedDeleteError =>
      'Identität konnte nicht gelöscht werden. Bitte versuche es erneut.';

  @override
  String get identityAdvancedDeletingProgress =>
      'Deine Identität wird gelöscht …';

  @override
  String identityAdvancedCopiedToClipboard(String label) {
    return '$label in die Zwischenablage kopiert';
  }

  @override
  String get identityAdvancedSecretCopiedWarning =>
      'Geheimer Schlüssel kopiert. Warnung: Andere Apps können deine Zwischenablage lesen. Füge ihn an einem sicheren Ort ein und leere deine Zwischenablage.';

  @override
  String get identityAdvancedMissingBody =>
      'Es ist keine Identität eingerichtet.';

  @override
  String get identityAdvancedPublicKeyLabel => 'Öffentlicher Schlüssel';

  @override
  String get identityAdvancedPublicKeyHexLabel =>
      'Öffentlicher Schlüssel (hex)';

  @override
  String get identityAdvancedCopyValue => 'Öffentlicher Schlüssel';

  @override
  String get identityAdvancedCopyPublicKeyTooltip =>
      'Öffentlichen Schlüssel kopieren';

  @override
  String get identityAdvancedCopyHexTooltip => 'Hex kopieren';

  @override
  String get identityAdvancedSecretKeyTitle => 'Geheimer Schlüssel';

  @override
  String get identityAdvancedSecretKeyWarning =>
      'Dein geheimer Schlüssel gewährt vollen Zugriff auf deine Identität. Teile ihn niemals mit jemandem.';

  @override
  String get identityAdvancedRevealSecretKey => 'Geheimen Schlüssel anzeigen';

  @override
  String get identityAdvancedHideSecretKey => 'Geheimen Schlüssel verbergen';

  @override
  String get identityAdvancedCopySecretKeyTooltip =>
      'Geheimen Schlüssel kopieren';

  @override
  String get identityAdvancedDeleteIdentityCta => 'Identität löschen';

  @override
  String get qrCodeLoadError =>
      'Beim Laden deines öffentlichen Schlüssels ist etwas schiefgelaufen. Bitte versuche es erneut.';

  @override
  String get qrCodeYourPublicKeyLabel => 'Dein öffentlicher Schlüssel';

  @override
  String get qrCodeWhatIsThisTitle => 'Was ist das?';

  @override
  String get qrCodeExplainerKeys =>
      'Haven basiert auf Nostr, einem offenen Netzwerk ohne Unternehmenskonto oder Registrierung dahinter. Deine Identität ist einfach ein Schlüsselpaar: ein geheimer Schlüssel, den nur du besitzt, und dieser daraus erzeugte öffentliche Schlüssel.';

  @override
  String get qrCodeExplainerUsername =>
      'Dein öffentlicher Schlüssel funktioniert wie ein Benutzername, den du gefahrlos teilen kannst. Andere scannen diesen Code oder fügen deinen öffentlichen Schlüssel ein, um dich zu einem Kreis einzuladen. Durch das Teilen wird nicht preisgegeben, wo du bist. Dein Anzeigename und dein Foto sind ohnehin schon öffentlich, hier kommt also nichts hinzu.';

  @override
  String get displayNameCardTitle => 'Anzeigename';

  @override
  String get displayNameCardLoadError =>
      'Dein Anzeigename konnte nicht geladen werden. Versuche es später erneut.';

  @override
  String get displayNameCardHint => 'Gib deinen Anzeigenamen ein';

  @override
  String get displayNameCardSavedLabel => 'Anzeigename gespeichert';

  @override
  String get displayNameCardSaveLabel => 'Anzeigenamen speichern';

  @override
  String get displayNameCardSavingLabel => 'Anzeigename wird gespeichert';

  @override
  String get displayNameCardRetryLabel =>
      'Speichern fehlgeschlagen. Wiederholen';

  @override
  String get displayNameCardSavedAnnouncement => 'Anzeigename gespeichert';

  @override
  String get displayNameCardSaveFailedAnnouncement =>
      'Speichern fehlgeschlagen, versuche es erneut';

  @override
  String get npubQrCopiedSnack =>
      'Öffentlicher Schlüssel in die Zwischenablage kopiert';

  @override
  String get npubQrCopyButton => 'Öffentlichen Schlüssel kopieren';

  @override
  String get circleMemberPublicKeyCopied =>
      'Öffentlicher Schlüssel in die Zwischenablage kopiert';

  @override
  String get circleMemberCopyPublicKeyHint => 'Öffentlichen Schlüssel kopieren';

  @override
  String get circleMemberSetNicknameMenuItem => 'Spitznamen festlegen';

  @override
  String get circleMemberCopyPublicKeyMenuItem =>
      'Öffentlichen Schlüssel kopieren';

  @override
  String get memberProfileRefreshErrorGeneric =>
      'Profile konnten nicht aktualisiert werden. Bitte versuche es erneut.';

  @override
  String get memberDetailSheetTitle => 'Mitgliedsdetails';

  @override
  String get memberNicknameSheetHint => 'Spitznamen eingeben';

  @override
  String get memberNicknameSheetLabel => 'Spitzname';

  @override
  String get memberNicknameSheetSave => 'Spitznamen speichern';

  @override
  String get memberNicknameSheetClear => 'Spitznamen entfernen';

  @override
  String get memberNicknameSheetSavedAnnouncement => 'Spitzname gespeichert';

  @override
  String get memberNicknameSheetClearedAnnouncement => 'Spitzname entfernt';

  @override
  String get memberNicknameSheetSavedLabel => 'Spitzname gespeichert';

  @override
  String get memberNicknameSheetNoneLabel => 'Kein Spitzname festgelegt';

  @override
  String get memberNicknameSheetSavingLabel => 'Spitzname wird gespeichert';

  @override
  String get memberNicknameSheetRetryLabel =>
      'Spitzname nicht gespeichert. Wiederholen';

  @override
  String get memberNicknameSheetSaveFailedAnnouncement =>
      'Spitzname nicht gespeichert, versuche es erneut';

  @override
  String get npubQrScanLabel => 'Scannen, um mich hinzuzufügen';

  @override
  String get npubQrSemanticsLabel =>
      'QR-Code für deinen öffentlichen Schlüssel';

  @override
  String get photoHeaderRemoveTitle => 'Profilfoto entfernen?';

  @override
  String get photoHeaderRemoveBody =>
      'Dadurch wird dein Foto aus deinem öffentlichen Profil entfernt. Die Bilddatei bleibt auf jedem Server, auf den sie hochgeladen wurde, und bereits heruntergeladene Kopien bleiben bei denen, die sie haben.';

  @override
  String get photoHeaderEditPhoto => 'Foto bearbeiten';

  @override
  String get photoHeaderRemove => 'Entfernen';

  @override
  String get photoHeaderViewPhotoSemantics => 'Profilfoto ansehen';

  @override
  String get photoHeaderAddPhotoSemantics => 'Profilfoto hinzufügen';

  @override
  String get photoHeaderChangePhotoSemantics => 'Profilfoto ändern';

  @override
  String get avatarPickerPhotoUpdatedAnnouncement => 'Foto aktualisiert.';

  @override
  String get avatarPickerPhotoRemoved => 'Foto entfernt.';

  @override
  String get avatarPickerRemoveError =>
      'Dein Foto konnte nicht entfernt werden. Bitte versuche es erneut.';

  @override
  String get avatarPickerUpdateError =>
      'Dein Foto konnte nicht aktualisiert werden. Bitte versuche es erneut.';

  @override
  String get avatarPickerCropTitle => 'Foto zuschneiden';

  @override
  String get avatarPickerCropDone => 'Fertig';

  @override
  String get avatarPickerCropCancel => 'Abbrechen';

  @override
  String get avatarFullscreenClose => 'Schließen';

  @override
  String get avatarFullscreenSemantics => 'Profilfoto, Vollbild';

  @override
  String get avatarFullscreenLoadError => 'Foto konnte nicht geladen werden';

  @override
  String get mapLocationOffMessage =>
      'Schalte den Standort ein, um dich und deine Kreise auf der Karte zu sehen.';

  @override
  String get mapGettingLocation => 'Standort wird ermittelt …';

  @override
  String get mapLocationOffTitle => 'Standort ist aus';

  @override
  String get mapLocationErrorTitle => 'Standortfehler';

  @override
  String get mapLocationUnavailable => 'Standort vorübergehend nicht verfügbar';

  @override
  String get mapLocationNoPermissionTitle =>
      'Haven darf deinen Standort nicht nutzen';

  @override
  String get mapLocationSharingStoppedServiceOff =>
      'Der Standort ist auf diesem Gerät ausgeschaltet, deshalb teilt Haven deinen Standort nicht mehr mit deinen Kreisen. Schalte den Standort wieder ein, damit das Teilen weitergeht.';

  @override
  String get mapLocationSharingStoppedPermission =>
      'Haven hat keine Berechtigung mehr für deinen Standort und teilt ihn deshalb nicht mehr. Erlaube den Standortzugriff, damit das Teilen weitergeht.';

  @override
  String get mapLocationSharingStoppedPermissionSettings =>
      'Der Standortzugriff für Haven ist in den Systemeinstellungen deaktiviert, deshalb wird dein Standort nicht mehr geteilt. Erlaube den Zugriff dort wieder, damit das Teilen weitergeht.';

  @override
  String get mapLocationSharingStoppedBoth =>
      'Haven teilt deinen Standort nicht mehr. Schalte den Standort auf diesem Gerät ein und erlaube Haven den Zugriff darauf.';

  @override
  String get mapLocationSharingStoppedUnknown =>
      'Haven erhält deinen Standort nicht mehr, deshalb wurde das Teilen gestoppt. Prüfe, ob der Standort eingeschaltet ist und ob Haven darauf zugreifen darf.';

  @override
  String get mapLocationAccessRestoredAnnouncement =>
      'Haven hat wieder Zugriff auf deinen Standort. Das Teilen läuft wieder.';

  @override
  String get clockSkewTitle => 'Die Uhr dieses Geräts geht falsch';

  @override
  String get clockSkewBodyRejected =>
      'Relays lehnen die Uhrzeit ab, die dieses Gerät allem mitgibt, was Haven sendet. Deshalb erreicht dein Standort deine Kreise möglicherweise nicht, und andere können dich möglicherweise nicht einladen. Aktiviere in den Systemeinstellungen die automatische Einstellung von Datum und Uhrzeit, um das zu beheben.';

  @override
  String get clockSkewBodyBehind =>
      'Dieses Gerät geht gegenüber dem Rest deiner Kreise nach, deshalb werden deine Standorte zwar gesendet, laufen aber zu früh ab, sodass deine Kreise einige oder alle davon verpassen können. Aktiviere in den Systemeinstellungen die automatische Einstellung von Datum und Uhrzeit, um das zu beheben.';

  @override
  String get clockSkewResolvedAnnouncement =>
      'Das Problem mit der Uhr besteht nicht mehr.';

  @override
  String get clockSkewTitleDisagreement =>
      'Eine Uhr in einem deiner Kreise geht falsch';

  @override
  String get clockSkewBodyDisagreement =>
      'Die Uhr dieses Geräts und die eines anderen Mitglieds weichen um zwei Minuten oder mehr voneinander ab. Wenn die Uhr dieses Geräts die falsche ist, können die Standorte, die es sendet, ablaufen, bevor sie jemand sieht. Aktiviere in den Systemeinstellungen die automatische Einstellung von Datum und Uhrzeit, um auszuschließen, dass es an diesem Gerät liegt.';

  @override
  String get clockSkewDisagreementResolvedAnnouncement =>
      'Die Warnung zur Uhr ist verschwunden.';

  @override
  String get sharingHealthTitleStopped =>
      'Das Teilen von Standorten ist gestoppt';

  @override
  String get sharingHealthTitleNotSending => 'Dein Standort wird nicht geteilt';

  @override
  String get sharingHealthTitleNotReceiving => 'Du empfängst keine Standorte';

  @override
  String sharingHealthNoUpdatesMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Keine Aktualisierungen seit etwa $countString Minuten',
      one: 'Keine Aktualisierungen seit etwa 1 Minute',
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
      other: 'Keine Aktualisierungen seit etwa $countString Stunden',
      one: 'Keine Aktualisierungen seit etwa 1 Stunde',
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
      other: 'Keine Aktualisierungen seit etwa $countString Tagen',
      one: 'Keine Aktualisierungen seit etwa 1 Tag',
    );
    return '$_temp0';
  }

  @override
  String get sharingHealthRepairAction => 'Reparieren';

  @override
  String get sharingHealthRepairScheduled =>
      'Haven wird diesen Kreis reparieren, sobald keine weiteren Änderungen an ihm mehr eintreffen. Die anderen Mitglieder ziehen nach, sobald ihre Telefone die Reparatur empfangen haben.';

  @override
  String get sharingHealthRepairNothingToDo =>
      'Gerade gibt es nichts zu reparieren. Haven versucht es weiter.';

  @override
  String get sharingHealthRepairUnresolvedAnnouncement =>
      'Das Teilen von Standorten funktioniert weiterhin nicht.';

  @override
  String get sharingHealthResumedAnnouncement =>
      'Das Teilen von Standorten funktioniert wieder.';

  @override
  String get sharingHealthTitleQuarantined =>
      'Haven kann diesen Kreis gerade nicht öffnen';

  @override
  String get sharingHealthBodyQuarantined =>
      'Beim Laden dieses Kreises auf diesem Telefon ist etwas schiefgelaufen. Der Kreis ist noch da.';

  @override
  String get sharingHealthTitleDisbanded => 'Dieser Kreis wurde beendet';

  @override
  String get sharingHealthBodyDisbanded =>
      'Ein Admin hat diesen Kreis beendet, daher wird mit ihm nichts mehr geteilt. Verlasse ihn, um ihn von diesem Telefon zu entfernen.';

  @override
  String get sharingHealthTitleRemoved => 'Du bist nicht mehr in diesem Kreis';

  @override
  String get sharingHealthBodyRemoved =>
      'Mit diesem Kreis wird nichts mehr geteilt. Falls du erneut eingeladen wirst, ist er wieder da, sobald du die Einladung annimmst. Verlasse ihn, um ihn von diesem Telefon zu entfernen.';

  @override
  String get sharingHealthQuarantineRetryHint =>
      'Versucht erneut, diesen Kreis zu laden';

  @override
  String get sharingHealthQuarantineRetryFailedAnnouncement =>
      'Haven kann diesen Kreis weiterhin nicht öffnen.';

  @override
  String get sharingHealthTitleUnrecoverable =>
      'Dieser Kreis funktioniert auf diesem Telefon nicht mehr';

  @override
  String get sharingHealthBodyUnrecoverable =>
      'Haven kann in diesem Kreis auf diesem Telefon keine Aktualisierungen mehr senden oder empfangen. Bitte einen der Admins dieses Kreises darum, dich zu entfernen und wieder hinzuzufügen. Wenn das niemand kann, erstelle einen neuen Kreis mit denselben Personen.';

  @override
  String get sharingHealthTitleStalled =>
      'Haven kann die Aktualisierungen dieses Kreises nicht lesen';

  @override
  String get sharingHealthBodyStalled =>
      'Dieses Telefon scheint eine Änderung am Kreis verpasst zu haben und konnte sie auf den Relays nicht finden. Bitte einen der Admins dieses Kreises darum, dich zu entfernen und wieder hinzuzufügen. Wenn das niemand kann, erstelle einen neuen Kreis mit denselben Personen.';

  @override
  String get sharingHealthTitlePaused => 'Haven hat diesen Kreis pausiert';

  @override
  String get sharingHealthBodyCollision =>
      'Haven hat auf diesem Telefon ein Problem mit diesem Kreis festgestellt und das Teilen mit ihm gestoppt, damit dein Standort privat bleibt. Beheben lässt sich das nur, indem du den Kreis verlässt. Um ihm wieder beizutreten, brauchst du eine neue Einladung.';

  @override
  String get sharingHealthBodyCannotCheck =>
      'Haven konnte diesen Kreis auf diesem Telefon nicht überprüfen und hat das Teilen mit ihm deshalb pausiert, damit dein Standort privat bleibt. Haven prüft ihn von allein erneut.';

  @override
  String get sharingHealthTitleLeaving => 'Du verlässt diesen Kreis';

  @override
  String get sharingHealthBodyLeaving =>
      'Solange Haven das Verlassen abschließt, wird mit diesem Kreis nichts geteilt. Das kann etwa einen Tag dauern. Sobald es abgeschlossen ist, verschwindet der Kreis von diesem Telefon.';

  @override
  String get sharingHealthBodyRemovalUnmade =>
      'Eine von dir angeforderte Entfernung wurde nicht durchgeführt. Deshalb hat Haven das Teilen deines Standorts mit diesem Kreis pausiert, damit ihn niemand sieht, den du entfernen wolltest.';

  @override
  String get sharingHealthBodyRemovalUnmadeNoNotice =>
      'Eine von dir angeforderte Entfernung wurde nicht durchgeführt. Deshalb hat Haven das Teilen deines Standorts mit diesem Kreis pausiert, damit ihn niemand sieht, den du entfernen wolltest. Öffne die Mitgliederliste, um zu sehen, wer noch im Kreis ist.';

  @override
  String get sharingHealthBodyDepartureDue =>
      'Jemand hat diesen Kreis verlassen, aber der Austritt ist noch nicht abgeschlossen. Bis dahin teilt Haven deinen Standort nicht mit diesem Kreis.';

  @override
  String get sharingHealthTitleBackgroundPaused =>
      'Das Teilen im Hintergrund ist für diesen Kreis pausiert';

  @override
  String get sharingHealthBodyAwaitsForeground =>
      'Die Relays dieses Kreises haben sich geändert, während Haven im Hintergrund lief. Haven schließt den Wechsel ab, während die App geöffnet ist, oder im Hintergrund, wenn Haven das Teilen von selbst wieder starten darf. Solange der Wechsel nicht abgeschlossen ist, wird mit diesem Kreis im Hintergrund nichts geteilt.';

  @override
  String get sharingHealthBodyAwaitingRelays =>
      'Eine Änderung an diesem Kreis wartet darauf, dass ein Relay sie bestätigt. Bis dahin sendet Haven deinen Standort nicht an diesen Kreis und zeigt keine neuen Standorte aus ihm an. Haven versucht es weiter, solange die App geöffnet ist, und auch im Hintergrund, wenn Haven das Teilen von selbst wieder starten darf.';

  @override
  String get sharingHealthTitleRelaysRequireAuth =>
      'Die Relays dieses Kreises nehmen Havens Nachrichten nicht an';

  @override
  String get sharingHealthBodyRelaysRequireAuth =>
      'Die Relays dieses Kreises nehmen Nachrichten nur von Apps an, die sich bei ihnen ausweisen. Haven weist sich beim Senden von Kreisnachrichten nicht aus, weil die Relays sonst erfahren würden, wer diese Nachrichten sendet. Deshalb können dein Standort und deine Änderungen diesen Kreis nicht erreichen. Wenn du weiter Standorte mit diesen Personen teilen möchtest, erstelle einen neuen Kreis.';

  @override
  String get sharingHealthBodyAcknowledged =>
      'Ein Relay hat eine Änderung an diesem Kreis angenommen, und Haven schließt sie gerade ab. Bis dahin warten die Aktualisierungen dieses Kreises.';

  @override
  String get sharingHealthBodyStagedWithoutRecord =>
      'Eine Änderung an diesem Kreis konnte nicht gespeichert werden und wurde deshalb nicht gesendet. Haven bringt das spätestens beim nächsten Start in Ordnung; bis dahin warten die Aktualisierungen dieses Kreises.';

  @override
  String get sharingHealthBodyStoredInput =>
      'Dieses Telefon hat Aktualisierungen für diesen Kreis, die es noch nicht verarbeiten konnte. Solange das nicht geschehen ist, teilt Haven deinen Standort nicht mit diesem Kreis.';

  @override
  String get sharingHealthBodySessionHeld =>
      'Haven schließt noch seine vorherige Verbindung, deshalb ist das Teilen von Standorten pausiert. Es geht weiter, sobald das abgeschlossen ist. Ein Neustart deines Telefons behebt das immer.';

  @override
  String get sharingHealthRepairHintAnyMember =>
      'Stellt die Verbindung zu den Relays wieder her, versucht erneut, deinen Standort zu senden, und gibt diesem Kreis möglicherweise neue Verschlüsselungsschlüssel';

  @override
  String get sharingHealthAttentionAnnouncement =>
      'Das Teilen von Standorten in diesem Kreis erfordert deine Aufmerksamkeit. Öffne die Kreisdetails, um zu sehen, warum.';

  @override
  String changeNoticeArrivedAnnouncement(String circleName) {
    return 'Zu den jüngsten Änderungen im Kreis $circleName gibt es einen Hinweis, der deine Aufmerksamkeit erfordert. Öffne die Kreisdetails dieses Kreises, um ihn zu lesen.';
  }

  @override
  String get circleDetailsAttentionTooltip =>
      'Kreisdetails, erfordert Aufmerksamkeit';

  @override
  String circleRowAttentionSemantics(String circleName) {
    return '$circleName, erfordert Aufmerksamkeit';
  }

  @override
  String get changeNoticeHeading => 'Änderungen an diesem Kreis';

  @override
  String get changeNoteRemovalUndone =>
      'Eine Änderung an diesem Kreis wurde nicht wirksam. Falls damit jemand entfernt werden sollte, ist jede betroffene Person noch im Kreis und kann sehen, was mit dem Kreis geteilt wird.';

  @override
  String get changeNoteChangeUndone =>
      'Eine Änderung an diesem Kreis wurde nicht wirksam, es hat sich also nichts geändert. Falls sie von dir stammt, nimm sie bei Bedarf erneut vor.';

  @override
  String get changeNoteMayBeOutOfStep =>
      'Eine Änderung an diesem Kreis hat die anderen möglicherweise erreicht, ohne dass dieses Telefon davon erfahren hat. Dieses Telefon ist daher vielleicht nicht mehr auf demselben Stand wie sie.';

  @override
  String get changeNoteReinviteOwed =>
      'Eine Person, die du eingeladen hast, ist in diesem Kreis aufgeführt, kann aber nicht beitreten, weil Haven ihre Einladung nicht senden kann. Entferne sie und füge sie erneut hinzu.';

  @override
  String get changeNoteChangeUnrecorded =>
      'Eine Änderung an diesem Kreis konnte nicht gespeichert werden und wurde deshalb nicht gesendet.';

  @override
  String get changeNoteQueuedChangeDropped =>
      'Eine ausstehende Änderung in diesem Kreis wurde verworfen, weil sie nicht mehr wie gewünscht durchgeführt werden konnte. Möglicherweise wurde sie bereits auf anderem Weg durchgeführt.';

  @override
  String get changeNoteQueuedChangesHeld =>
      'Einige Änderungen an diesem Kreis warten noch darauf, durchgeführt zu werden.';

  @override
  String get changeNoteQueuedRemovalDropped =>
      'Eine von dir angeforderte Entfernung in diesem Kreis wurde nicht durchgeführt. Wer entfernt werden sollte, ist möglicherweise noch im Kreis.';

  @override
  String get changeNoteChangeWithdrawn =>
      'Die Änderung eines anderen Mitglieds an diesem Kreis hat eine deiner Änderungen ersetzt, deshalb wurde deine nicht durchgeführt. Nimm sie bei Bedarf erneut vor.';

  @override
  String get changeNoteWelcomeOwed =>
      'Haven konnte nicht bestätigen, dass eine Einladung in diesen Kreis gesendet wurde. Ist die Person nicht beigetreten, entferne sie und füge sie erneut hinzu, um eine neue Einladung zu senden. Hilft das nicht, muss die Person möglicherweise die Relays ändern, über die sie Einladungen empfängt.';

  @override
  String get changeNoteWelcomeTooLarge =>
      'Eine Einladung in diesen Kreis konnte nicht gesendet werden, weil sie für jedes Relay zu groß ist, über das die eingeladene Person Einladungen empfängt. Die Person nur erneut hinzuzufügen, hilft nicht. Zuerst braucht sie zum Empfangen von Einladungen ein Relay, das größere Nachrichten annimmt. Danach kannst du die Person entfernen und erneut hinzufügen.';

  @override
  String get changeNoteCircleFull =>
      'Eine Einladung in diesen Kreis wartete noch darauf, gesendet zu werden, und wurde verworfen, weil der Kreis nicht alle aufnehmen kann, die sie hinzufügen würde. Es wurde niemand hinzugefügt.';

  @override
  String get changeNoteUnreadLocation =>
      'Einige kürzlich an diesen Kreis gesendete Aktualisierungen konnten auf diesem Telefon nicht geöffnet werden.';

  @override
  String get changeNoticeStillInCircleLabel => 'Noch im Kreis:';

  @override
  String get changeNoticeRemoveAgain => 'Erneut entfernen';

  @override
  String get changeNoticeReviewMembers => 'Mitglieder prüfen';

  @override
  String get changeNoticeKeepMembers => 'Im Kreis behalten';

  @override
  String get changeNoticeKeepConfirmTitle => 'Im Kreis behalten?';

  @override
  String get changeNoticeKeepConfirmBody =>
      'Haven pausiert das Teilen mit diesem Kreis dann nicht mehr wegen dieser Entfernung. Wer entfernt werden sollte und noch im Kreis ist, bleibt darin und kann deinen Standort sehen, wann immer Haven ihn mit diesem Kreis teilt.';

  @override
  String get changeNoticeKeepConfirmAction => 'Behalten';

  @override
  String circleMemberLastSeenMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Zuletzt gesehen vor $countString Minuten',
      one: 'Zuletzt gesehen vor 1 Minute',
    );
    return '$_temp0';
  }

  @override
  String get mapThisLocation => 'diesen Standort';

  @override
  String get mapMemberFallbackName => 'Mitglied';

  @override
  String mapOpenInAppleMapsTitle(String label) {
    return '$label in Apple Maps öffnen?';
  }

  @override
  String get mapOpenInAppleMapsBody =>
      'Nur die Kartenkoordinate wird an Apple Maps gesendet, niemals ein Name oder eine Identität.';

  @override
  String get mapOpenInAppleMapsConfirm => 'In Apple Maps öffnen';

  @override
  String get mapOpenMapsError => 'Maps konnte nicht geöffnet werden';

  @override
  String get mapControlsZoomIn => 'Vergrößern';

  @override
  String get mapControlsZoomOut => 'Verkleinern';

  @override
  String get mapControlsRecenter => 'Neu zentrieren';

  @override
  String get mapControlsRecenterFab => 'Auf meinen Standort zentrieren';

  @override
  String get mapAttributionCreditsButton => 'Karten-Credits und Lizenz';

  @override
  String get userLocationMarkerSemantics => 'Markierung deines Standorts';

  @override
  String userLocationMarkerApproximateSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Dein ungefährer Standort, zuletzt ermittelt vor $countString Minuten',
      one: 'Dein ungefährer Standort, zuletzt ermittelt vor 1 Minute',
      zero:
          'Dein ungefährer Standort, zuletzt ermittelt vor weniger als einer Minute',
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
      other: 'vor $countString Minuten',
      one: 'vor 1 Minute',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerNamedSemantics(String name) {
    return 'Mitgliedsmarkierung von $name';
  }

  @override
  String get memberMarkerGenericSemantics => 'Mitgliedsmarkierung';

  @override
  String memberMarkerLastSeenSemantics(String base, String age) {
    return '$base, zuletzt gesehen $age';
  }

  @override
  String memberMarkerOffScreenSemantics(String name, String direction) {
    return '$name ist außerhalb des Bildschirms im $direction. Zum Anzeigen tippen';
  }

  @override
  String memberMarkerOffScreenGenericSemantics(String direction) {
    return 'Ein Mitglied ist außerhalb des Bildschirms im $direction. Zum Anzeigen tippen';
  }

  @override
  String get compassNorth => 'Norden';

  @override
  String get compassNorthEast => 'Nordosten';

  @override
  String get compassEast => 'Osten';

  @override
  String get compassSouthEast => 'Südosten';

  @override
  String get compassSouth => 'Süden';

  @override
  String get compassSouthWest => 'Südwesten';

  @override
  String get compassWest => 'Westen';

  @override
  String get compassNorthWest => 'Nordwesten';

  @override
  String get commonAdd => 'Hinzufügen';

  @override
  String get addRelaySheetTitleInbox => 'Posteingangs-Relay hinzufügen';

  @override
  String get addRelaySheetTitleKeyPackage => 'KeyPackage-Relay hinzufügen';

  @override
  String get addRelaySheetTitleProfile => 'Profil-Relay hinzufügen';

  @override
  String get addRelaySheetHint => 'wss://relay.example.com';

  @override
  String get addRelaySheetPasteTooltip => 'Aus Zwischenablage einfügen';

  @override
  String get addRelaySheetErrorEmpty => 'Gib eine Relay-Adresse ein.';

  @override
  String get addRelaySheetErrorInsecureScheme =>
      'Verwende wss://, damit der Datenverkehr zu diesem Relay verschlüsselt ist.';

  @override
  String get addRelaySheetErrorHasCredentials =>
      'Die Relay-URL darf keine Anmeldedaten enthalten.';

  @override
  String get addRelaySheetErrorInvalidFormat =>
      'Gib eine Relay-Adresse wie wss://relay.example.com ein.';

  @override
  String get avatarSemanticsLabel => 'Benutzer-Avatar';

  @override
  String avatarSemanticsFor(String initials) {
    return 'für $initials';
  }

  @override
  String get avatarSemanticsOnline => 'Online';

  @override
  String get avatarSemanticsOffline => 'Offline';
}
