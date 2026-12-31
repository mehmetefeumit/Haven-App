// ignore: unused_import
import 'package:intl/intl.dart' as intl;
import 'app_localizations.dart';

// ignore_for_file: type=lint

/// The translations for Russian (`ru`).
class AppLocalizationsRu extends AppLocalizations {
  AppLocalizationsRu([String locale = 'ru']) : super(locale);

  @override
  String get appearanceTitle => 'Оформление';

  @override
  String get appearanceThemeHeader => 'Тема';

  @override
  String get appearanceThemeSystem => 'Как в системе';

  @override
  String get appearanceThemeSystemSubtitle => 'Следовать настройкам устройства';

  @override
  String get appearanceThemeLight => 'Светлая';

  @override
  String get appearanceThemeLightSubtitle => 'Всегда светлая тема';

  @override
  String get appearanceThemeDark => 'Тёмная';

  @override
  String get appearanceThemeDarkSubtitle => 'Всегда тёмная тема';

  @override
  String get appearanceLanguageTitle => 'Язык';

  @override
  String get languageSystemDefault => 'Как в системе';

  @override
  String get commonTryAgain => 'Повторить';

  @override
  String get commonDismiss => 'Закрыть';

  @override
  String get commonSettings => 'Настройки';

  @override
  String get commonInvitations => 'Приглашения';

  @override
  String commonPendingInvitations(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString ожидающего приглашения',
      many: '$countString ожидающих приглашений',
      few: '$countString ожидающих приглашения',
      one: '$countString ожидающее приглашение',
    );
    return '$_temp0';
  }

  @override
  String get commonBack => 'Назад';

  @override
  String get commonContinue => 'Продолжить';

  @override
  String get commonSkip => 'Пропустить';

  @override
  String get commonRetry => 'Повторить';

  @override
  String onboardingStepOf(int current, int total) {
    final intl.NumberFormat currentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String currentString = currentNumberFormat.format(current);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Шаг $currentString из $totalString';
  }

  @override
  String get onboardingAppName => 'Haven';

  @override
  String get onboardingWelcomeHeadline =>
      'Приватный и устойчивый к цензуре обмен местоположением.';

  @override
  String get onboardingWelcomeCta => 'Начать';

  @override
  String get onboardingValueProp1Title => 'Вас видят только ваши круги';

  @override
  String get onboardingValueProp2Title => 'Никто не может его отключить';

  @override
  String get onboardingValueProp3Title => 'Аккаунт не нужен';

  @override
  String get onboardingValueProp1Summary =>
      'Шифруется на устройстве — прочитают только выбранные вами круги. Даже реле, через которые оно проходит, прочитать его не могут.';

  @override
  String get onboardingValueProp2Summary =>
      'Без центрального сервера. Работает через независимые реле. Их держат многие люди, поэтому ни одна компания не может всё отключить.';

  @override
  String get onboardingValueProp3Summary =>
      'Ни почты, ни телефона, ни регистрации. Секретный ключ никогда не покидает ваш телефон. Оставьте анонимное имя от Haven или выберите своё.';

  @override
  String get onboardingCreateIdentityTitle => 'Создайте свою личность';

  @override
  String get onboardingCreateIdentityCta => 'Создать личность';

  @override
  String get onboardingCreateIdentityLoading => 'Настраиваем…';

  @override
  String get onboardingFinishingSetup => 'Завершаем настройку…';

  @override
  String get onboardingFinishSetupError =>
      'Не удалось завершить настройку аккаунта. Проверьте соединение и попробуйте снова.';

  @override
  String get onboardingFinishSetupClockError =>
      'Не удалось завершить настройку аккаунта, потому что реле отклоняют время этого телефона. Включите в системных настройках автоматическую установку даты и времени, а затем попробуйте снова.';

  @override
  String get onboardingCreateIdentityImportPrompt => 'Уже есть ключ?';

  @override
  String get onboardingCreateIdentityImportLink => 'Импортировать его';

  @override
  String get onboardingCreateIdentityError =>
      'Не удалось создать личность. Пожалуйста, повторите попытку.';

  @override
  String get onboardingImportTitle => 'Импортируйте существующий ключ';

  @override
  String get onboardingImportBody =>
      'Вставьте секретный ключ, который вы сохранили из другого совместимого с Haven приложения.';

  @override
  String get onboardingImportHint => 'nsec1…';

  @override
  String get onboardingImportCta => 'Импортировать';

  @override
  String get onboardingImportLoading => 'Импортируем…';

  @override
  String get onboardingImportInvalid =>
      'Это не похоже на действительный секретный ключ. Проверьте и попробуйте снова.';

  @override
  String get onboardingImportError =>
      'Не удалось импортировать этот ключ. Проверьте и попробуйте снова.';

  @override
  String get onboardingDisplayNameHint => 'например, Алекс';

  @override
  String get onboardingDisplayNameError =>
      'Не удалось сохранить имя. Пожалуйста, повторите попытку.';

  @override
  String get onboardingPhotoNotSaved =>
      'Не удалось сохранить ваше фото. Его можно добавить позже в разделе Настройки → Личность.';

  @override
  String get onboardingAddPhotoOptional => 'Добавить фото (необязательно)';

  @override
  String get commonCancel => 'Отмена';

  @override
  String get commonOpenSettings => 'Открыть настройки';

  @override
  String get settingsTitle => 'Настройки';

  @override
  String get settingsIdentityTitle => 'Личность';

  @override
  String get settingsRelaysTitle => 'Реле';

  @override
  String get settingsLocationTitle => 'Местоположение';

  @override
  String get settingsLocationSubtitleOn => 'Фоновый обмен включён';

  @override
  String get settingsLocationSubtitleOff => 'Только пока Haven открыт';

  @override
  String get settingsMapStyleTitle => 'Стиль карты';

  @override
  String get settingsAboutTitle => 'О приложении';

  @override
  String get diagnosticReportTitle => 'Диагностический отчёт';

  @override
  String get diagnosticReportIntro =>
      'Краткая сводка о работе обмена местоположением, приглашений и реле на этом устройстве — её можно приложить к сообщению об ошибке. Сам отчёт написан на английском языке, чтобы команда Haven могла его прочитать.';

  @override
  String get diagnosticReportPrivacy =>
      'В отчёте нет ни имён, ни местоположений, ни ключей, ни адресов реле. Haven никогда никуда его не отправляет — только вы решаете, кому его показать.';

  @override
  String get diagnosticReportBuilding => 'Готовим отчёт';

  @override
  String get diagnosticReportCopy => 'Скопировать отчёт';

  @override
  String get diagnosticReportCopied => 'Отчёт скопирован в буфер обмена';

  @override
  String get settingsDebugOverlayTitle => 'Оверлей журнала отладки';

  @override
  String get settingsDebugOverlaySubtitle => 'Показывать журнал на экране';

  @override
  String get relaySettingsTitle => 'Реле';

  @override
  String get relaySettingsNoIdentityTitle => 'Нет личности';

  @override
  String get relaySettingsNoIdentityMessage =>
      'Сначала создайте личность, чтобы управлять реле.';

  @override
  String get relaySettingsLoadIdentityError => 'Не удалось загрузить личность.';

  @override
  String get relaySettingsInboxTitle => 'Мои входящие реле';

  @override
  String get relaySettingsKeyPackageTitle => 'Мои реле KeyPackage';

  @override
  String get relaySettingsProfileTitle => 'Мои реле профиля';

  @override
  String get relaySettingsProfileUnderflowTitle =>
      'Запросы профилей приостановлены';

  @override
  String get relaySettingsProfileUnderflowMessage =>
      'Осталось слишком мало реле профиля, поэтому имена и фото участников перестанут обновляться.';

  @override
  String get relaySettingsProfileUnderflowRestoreButton =>
      'Восстановить реле профиля по умолчанию';

  @override
  String get relaySettingsLoadRelaysError => 'Не удалось загрузить реле.';

  @override
  String get relaySettingsAddRelay => 'Добавить реле';

  @override
  String get relaySettingsRestoreDefaults => 'Восстановить по умолчанию';

  @override
  String get relaySettingsAddRelayError => 'Не удалось добавить реле.';

  @override
  String get relaySettingsRemoveRelayError => 'Не удалось удалить реле.';

  @override
  String get relaySettingsRestoreTitle => 'Восстановить реле по умолчанию?';

  @override
  String relaySettingsRestoreBody(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Ваши текущие $countString реле будут заменены реле Haven по умолчанию. Это действие нельзя отменить.',
      many:
          'Ваши текущие $countString реле будут заменены реле Haven по умолчанию. Это действие нельзя отменить.',
      few:
          'Ваши текущие $countString реле будут заменены реле Haven по умолчанию. Это действие нельзя отменить.',
      one:
          'Ваш текущий список из $countString реле будет заменён реле Haven по умолчанию. Это действие нельзя отменить.',
    );
    return '$_temp0';
  }

  @override
  String get relaySettingsRestoreConfirm => 'Восстановить';

  @override
  String get relaySettingsRestoreSuccess =>
      'Значения по умолчанию восстановлены.';

  @override
  String get relaySettingsRestoreError =>
      'Не удалось восстановить значения по умолчанию.';

  @override
  String relaySettingsRemoveTooltip(String url) {
    return 'Удалить $url';
  }

  @override
  String get relaySettingsStatusChecking => 'Проверка';

  @override
  String relaySettingsKindLine(String kind, String status) {
    return '$kind: $status';
  }

  @override
  String get relaySettingsKindKeyPackage => 'KeyPackage';

  @override
  String get relaySettingsKindRelayList => 'Список реле';

  @override
  String get relaySettingsKindInboxList => 'Список входящих реле';

  @override
  String get relaySettingsPresencePublished => 'Опубликовано';

  @override
  String get relaySettingsPresenceMissing => 'Отсутствует';

  @override
  String get relaySettingsPresenceOutdated => 'Старая версия';

  @override
  String get relaySettingsLookupTitle => 'Реле для поиска';

  @override
  String get relaySettingsPublishingHeld =>
      'Haven не будет публиковать ваши настройки реле и ключ приглашения, пока вы не ответите на уведомление о сбросе настроек реле';

  @override
  String get relaySettingsStatusNotChecked => 'Не проверено';

  @override
  String get relaySettingsPresencePublishing => 'Публикация…';

  @override
  String get relaySettingsPresenceRefused => 'Реле отклонило';

  @override
  String get relaySettingsPresenceUnconfirmed => 'Реле не подтвердило';

  @override
  String get relaySettingsPresenceNoAnswer => 'Не удалось проверить';

  @override
  String get relaySettingsPresenceHeld => 'Приостановлено';

  @override
  String relaySettingsInfoTooltip(String section) {
    return 'О разделе «$section»';
  }

  @override
  String get relaySettingsInboxInfoWhat =>
      'Когда вас приглашают в круг, приглашение доставляется на эти реле. Реле — это независимые серверы, которые передают сообщения дальше. Haven проверяет их на наличие новых приглашений.';

  @override
  String get relaySettingsInboxInfoKeeps =>
      'Здесь Haven хранит ваш список входящих реле. Это короткая публичная запись о том, какие реле служат вам входящими, чтобы люди знали, куда отправлять приглашения. Копия также попадает на реле для поиска — они ниже на этой странице. Приглашения запечатаны так, что открыть их можете только вы.';

  @override
  String get relaySettingsInboxInfoMissing =>
      'Пользователи Haven ищут ваш список входящих реле на реле для поиска, а другие приложения могут искать его на ваших собственных реле, поэтому Haven хранит копию и там, и там. В каждой строке видно, есть ли на этом реле текущая версия.';

  @override
  String get relaySettingsInboxInfoActions =>
      'Вы можете добавлять реле, которым доверяете, и удалять те, что вам больше не нужны. Haven не даст удалить последнее реле из этого списка. Все реле в этом списке публичны: любой может увидеть их в вашем списке входящих реле. Когда вы удаляете реле, Haven просит его удалить ваш старый список.';

  @override
  String get relaySettingsInboxInfoTechnical =>
      'Для тех, кому интересны технические детали: ваш список входящих реле — это событие Nostr kind 10050, а приглашения приходят в виде событий kind 1059, упакованных в gift wrap.';

  @override
  String get relaySettingsKeyPackageInfoWhat =>
      'Чтобы добавить вас в круг, приглашающему нужен ваш ключ приглашения — он называется KeyPackage. Haven хранит его на этих реле, чтобы вас могли пригласить, даже когда ваш телефон выключен.';

  @override
  String get relaySettingsKeyPackageInfoKeeps =>
      'Здесь Haven хранит две вещи: ваш KeyPackage и ваш список реле — короткую публичную запись о том, на каких реле хранится ваш KeyPackage. Копия списка реле также попадает на реле для поиска. Сам KeyPackage отправляется только на реле из этого списка. После того как его используют, Haven заменяет его новым, а также время от времени обновляет его.';

  @override
  String get relaySettingsKeyPackageInfoMissing =>
      'В каждой строке видно, есть ли на этом реле ваш текущий KeyPackage и список реле. Если на реле нет вашего KeyPackage или там хранится старый, который Haven уже заменил, люди, которые ищут его там, возможно, не смогут вас пригласить.';

  @override
  String get relaySettingsKeyPackageInfoActions =>
      'Вы можете добавлять и удалять реле. Haven не даст удалить последнее реле из этого списка. Все реле в этом списке публичны: любой может увидеть их в вашем списке реле. Когда вы удаляете реле, Haven просит его удалить ваш старый список реле.';

  @override
  String get relaySettingsKeyPackageInfoTechnical =>
      'Для тех, кому интересны технические детали: KeyPackage — это событие Marmot kind 30443, а список реле — событие NIP-65 kind 10002.';

  @override
  String get relaySettingsProfileInfoWhat =>
      'Когда вы сохраняете имя или фото, Haven отправляет ваш публичный профиль на эти реле. Здесь же Haven ищет имена и фото других участников.';

  @override
  String get relaySettingsProfileInfoKeeps =>
      'Ваш профиль на этих реле может найти любой. Само фото хранится на отдельном сервере для фотографий, а в профиле указан его веб-адрес.';

  @override
  String get relaySettingsProfileInfoPrivacy =>
      'Haven отправляет ваш профиль только на эти реле и держит их отдельно от реле, через которые идут ваши приглашения. Поскольку профиль публичный, другие приложения могут скопировать его в другие места. Haven хранит этот список на вашем телефоне и никогда его не публикует. Реле в этом списке, через которое идёт и другой ваш трафик Haven, отмечено предупреждением.';

  @override
  String get relaySettingsProfileInfoActions =>
      'Вы можете добавлять реле. Встроенные реле профиля Haven удалить нельзя: Haven всегда добавляет их обратно. В этом разделе у реле нет значков; сохранённый вами профиль показан на странице «Личность».';

  @override
  String get relaySettingsProfileInfoTechnical =>
      'Для тех, кому интересны технические детали: ваш профиль — это событие Nostr kind 0, а фото хранится на сервере Blossom.';

  @override
  String get relaySettingsLookupInfoWhat =>
      'Реле для поиска — это известные публичные реле, на которых приложения ищут реле человека, когда знают только его аккаунт. Их выбрал Haven, и они одинаковы для всех, кто пользуется Haven. Haven также использует их, чтобы находить людей, которых вы приглашаете.';

  @override
  String get relaySettingsLookupInfoKeeps =>
      'Чтобы вас мог пригласить даже тот, кто знает только ваш аккаунт, Haven копирует сюда без изменений ваш список входящих реле и ваш список реле. Если в этих списках указано частное реле, его адрес здесь тоже виден. В этой роли Haven копирует сюда только эти два списка. Некоторые реле для поиска одновременно служат входящими реле и реле KeyPackage Haven по умолчанию; пока они есть в ваших списках, на них хранится и то, что описано в тех разделах.';

  @override
  String get relaySettingsLookupInfoMissing =>
      'В каждой строке видно, есть ли на этом реле текущие версии обоих списков. Если на реле для поиска их нет или там старые версии, люди, которые ищут вас там, могут вас не найти. Одно и то же реле может быть в нескольких разделах; каждый раздел показывает только то, что нужно для его роли.';

  @override
  String get relaySettingsLookupInfoActions =>
      'Этот список встроен в Haven, поэтому изменить его здесь нельзя. Списками входящих реле и реле KeyPackage выше управляете вы.';

  @override
  String get relaySettingsLookupInfoTechnical =>
      'Для тех, кому интересны технические детали: Haven копирует на эти реле ваши события kind 10050 и kind 10002; kind 30443 отправляется только на ваши реле KeyPackage.';

  @override
  String get relaySettingsLegendTitle => 'Что означают значки';

  @override
  String get relaySettingsLegendCurrent =>
      'Опубликовано: на этом реле есть текущая версия.';

  @override
  String get relaySettingsLegendPublishing =>
      'Публикация: Haven отправил данные и ждёт подтверждения от реле.';

  @override
  String get relaySettingsLegendChecking =>
      'Проверка или ещё не проверено: Haven выясняет у реле, что на нём есть, или ещё не обращался к нему.';

  @override
  String get relaySettingsLegendNotOnRelay =>
      'Пока нет на этом реле: данные отсутствуют, это старая версия, реле их отклонило или не подтвердило. Нажмите на значок, чтобы узнать, что именно. Haven выполняет проверку при каждом запуске. Пока приложение открыто, Haven также проверяет ваш KeyPackage примерно каждые 10 минут, а ваши списки — примерно каждые 30 минут. Если на реле всё ещё нет текущей версии, Haven отправляет её снова. Если реле отклонило ваш KeyPackage или не подтвердило его, Haven может выждать дольше, прежде чем отправить его снова. Haven также может отправлять ваш KeyPackage в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если у одного из ваших реле постоянно виден этот значок, это реле можно заменить другим.';

  @override
  String get relaySettingsLegendKeyPackageClock =>
      'Если часы этого телефона спешили, когда создавался ваш KeyPackage, другие люди поначалу, возможно, не смогут вас пригласить, даже если на реле ваш KeyPackage показан как опубликованный. Возможно, им придётся ждать, пока на самом деле не наступит время, которое этот телефон показывал в тот момент.';

  @override
  String get relaySettingsLegendNoAnswer =>
      'Не удалось проверить: реле не ответило — возможно, вы не в сети или оно не работает. Haven спросит снова при следующей проверке.';

  @override
  String get relaySettingsLegendHeld =>
      'Приостановлено: Haven пока не публикует эти данные. Причина указана в примечании на этой странице.';

  @override
  String get relaySettingsHeldNoRelays =>
      'Если в списке выше нет ни одного реле, Haven некуда его публиковать. Нажмите «Восстановить по умолчанию» в каждом пустом списке, чтобы снова его опубликовать.';

  @override
  String get relaySettingsHeldNotYetPublished =>
      'Haven ещё не опубликовал один из ваших списков реле. Он сделает это при следующей проверке.';

  @override
  String relaySettingsCheckSettled(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Проверка реле завершена. Актуальность не подтверждена для $count реле.',
      many:
          'Проверка реле завершена. Актуальность не подтверждена для $count реле.',
      few:
          'Проверка реле завершена. Актуальность не подтверждена для $count реле.',
      one:
          'Проверка реле завершена. Актуальность не подтверждена для $count реле.',
      zero: 'Проверка реле завершена. Всё актуально.',
    );
    return '$_temp0';
  }

  @override
  String relaySettingsAddedRelayUpToDate(String relay) {
    return 'На $relay всё актуально.';
  }

  @override
  String relaySettingsAddedRelayNotUpToDate(String relay) {
    return 'Актуальность данных на $relay не подтверждена. Причина указана в строке этого реле.';
  }

  @override
  String get relaySettingsEmptyTitle => 'Реле не настроены';

  @override
  String get relaySettingsEmptyMessage =>
      'Нужно хотя бы одно реле, чтобы вас могли найти. Нажмите ниже, чтобы восстановить реле Haven по умолчанию.';

  @override
  String get relaySettingsProfileContaminationTooltip =>
      'Через это реле идёт и другой трафик Haven';

  @override
  String relaySettingsProfileContaminationSemantics(String url) {
    return 'Предупреждение: через $url идёт и другой ваш трафик Haven, поэтому это реле может связать ваш профиль с этим трафиком';
  }

  @override
  String get relaySettingsInboxRefused =>
      'Это реле не дало Haven прочитать ваши приглашения. Удалите его или добавьте другое реле.';

  @override
  String get relaySettingsInboxRefusedTooltip =>
      'Не дало Haven прочитать приглашения';

  @override
  String relaySettingsInboxRefusedSemantics(String url) {
    return 'Предупреждение: реле $url не дало Haven прочитать ваши приглашения';
  }

  @override
  String get relaySettingsInboxAllRefusedTitle =>
      'Ни одно из ваших входящих реле не дало Haven прочитать приглашения';

  @override
  String get relaySettingsInboxAllRefusedMessage =>
      'Приглашения не будут до вас доходить, пока хотя бы одно из ваших входящих реле не даст Haven их прочитать. Восстановите реле по умолчанию или добавьте другое реле.';

  @override
  String get locationSettingsTitle => 'Местоположение';

  @override
  String get locationSettingsDisabledSnack => 'Фоновый обмен отключён';

  @override
  String get locationSettingsEnabledSnack => 'Фоновый обмен включён';

  @override
  String get locationSettingsNotificationDeniedSnack =>
      'Для фонового обмена нужно уведомление, чтобы Android не останавливал его. Пока он выключен. Разрешите уведомления для Haven, чтобы включить его.';

  @override
  String get locationSettingsBatteryOptSnack =>
      'Включено. На некоторых телефонах оптимизация батареи может приостанавливать обмен. Исключите Haven из оптимизации батареи, чтобы он работал надёжно.';

  @override
  String get locationSettingsBatteryOptNote =>
      'Оптимизация батареи для Haven всё ещё включена. На некоторых телефонах она без предупреждения останавливает фоновый обмен. Исключите Haven, чтобы обмен работал надёжно.';

  @override
  String get locationSettingsAndroidBackgroundRestrictedNote =>
      'Android ограничивает использование батареи приложением Haven в фоне, поэтому обмен может остановиться и не возобновиться сам. Изменить это можно в настройках приложения Haven, в параметрах батареи.';

  @override
  String get locationSettingsIosBackgroundRefreshNote =>
      'Для Haven выключено «Обновление контента», поэтому после закрытия Haven iOS может не запустить его снова в фоне.';

  @override
  String get locationSettingsIosLowPowerNote =>
      'Включён режим энергосбережения. Он приостанавливает «Обновление контента», поэтому iOS может не запустить Haven снова в фоне, пока режим энергосбережения не будет выключен.';

  @override
  String get locationSettingsErrorSnack => 'Что-то пошло не так';

  @override
  String get locationSettingsIntro =>
      'Haven делится вашим местоположением с вашими кругами всё время, пока приложение открыто. Включите этот параметр — и круги будут видеть его и тогда, когда Haven работает в фоне. Если закрыть Haven смахиванием, этот параметр не выключится: выключить его можно только переключателем ниже.';

  @override
  String get locationSettingsIntroAndroid =>
      'Обмен продолжается, даже если смахнуть Haven из списка недавних приложений. После обычной перезагрузки телефона или обновления Haven обмен возобновится сам, если для Haven выбран доступ к местоположению в любом режиме (на Android 10 и более ранних версиях — если Haven вообще разрешён доступ к местоположению). Если такого доступа нет или если телефон внезапно выключился либо дал сбой, обмен не возобновится, а Haven покажет уведомление: нажмите на него, чтобы возобновить обмен. Это уведомление Haven показывает только один раз по каждой причине, а не каждый раз. Если остановить Haven средствами Android — кнопкой «Остановить» в списке активных приложений или в сведениях о приложении, — обмен не возобновится, пока вы не откроете Haven.';

  @override
  String get locationSettingsIntroAndroidNoUpdateResume =>
      'Обмен продолжается, даже если смахнуть Haven из списка недавних приложений. После обычной перезагрузки телефона обмен возобновится сам, если для Haven выбран доступ к местоположению в любом режиме. Если такого доступа нет, если Haven обновился или если телефон внезапно выключился либо дал сбой, обмен не возобновится, а Haven покажет уведомление: нажмите на него, чтобы возобновить обмен. Это уведомление Haven показывает только один раз по каждой причине, а не каждый раз. Если остановить Haven средствами Android — кнопкой «Остановить» в списке активных приложений или в сведениях о приложении, — обмен не возобновится, пока вы не откроете Haven.';

  @override
  String get locationSettingsIntroIos =>
      'Если выбран доступ к геопозиции «Всегда», после закрытия Haven обмен может возобновиться сам, даже если вы оставались на месте; когда это произойдёт, решает iOS, поэтому возобновление не гарантируется. iOS может запустить Haven, когда вы переместитесь на несколько сотен метров, а также когда обновляет контент приложений в фоне. Если смахнуть Haven, чтобы закрыть его, обмен всё равно может возобновиться сам, но обычно iOS ждёт, пока вы переместитесь на несколько сотен метров. После перезагрузки телефона для этого нужно ещё и разблокировать его. Если выбран доступ «При использовании приложения», обмен прекращается после закрытия Haven и возобновляется, когда вы его открываете.';

  @override
  String get locationSettingsToggleTitle => 'Делиться в фоне';

  @override
  String get locationSettingsToggleSubtitle =>
      'Продолжать делиться, пока Haven работает в фоне';

  @override
  String get locationSettingsIosLimitedNote =>
      'Обмен продолжает работать в фоне и при текущем разрешении, и всё это время iOS показывает вверху экрана свою синюю полосу геопозиции. Если Haven будет закрыт, обмен остановится до тех пор, пока вы снова его не откроете. Если в Настройках выбрать для Haven доступ к геопозиции «Всегда», после закрытия Haven обмен сможет возобновиться сам, даже если вы оставались на месте; когда это произойдёт, решает iOS. При доступе «Всегда» iOS может показывать в строке состояния свою стрелку геопозиции вместо этой полосы.';

  @override
  String get locationSettingsResumeConsentNote =>
      'Фоновый обмен включён. Если он остановится, например после перезагрузки телефона, Haven не возобновит его сам, пока вы не согласитесь с обновлённым описанием фонового обмена.';

  @override
  String get locationSettingsResumeConsentAction => 'Открыть описание';

  @override
  String locationSettingsAndroidAllTimeNote(String optionLabel) {
    return 'Для Haven не выбран вариант доступа к местоположению «$optionLabel», поэтому после перезагрузки телефона или обновления Haven обмен не возобновится сам и останется остановленным, пока вы не откроете Haven. Haven напомнит об этом уведомлением только в первый раз.';
  }

  @override
  String get locationSettingsAndroidAllTimeAction => 'Изменить разрешение';

  @override
  String get locationBackgroundAllTimeOptionFallback =>
      'Разрешить в любом режиме';

  @override
  String get locationSettingsAndroidHeader => 'Настройки ОС для надёжности';

  @override
  String get locationSettingsAndroidNotification =>
      'Haven нужно постоянное уведомление, чтобы Android поддерживал работу фоновой службы. Если вы отклонили разрешение на уведомления, откройте Настройки и разрешите уведомления для Haven.';

  @override
  String get locationSettingsAndroidBattery =>
      'Для надёжного фонового обмена также исключите Haven из оптимизации батареи. Перейдите в Настройки → Приложения → Haven → Батарея → Без ограничений.';

  @override
  String get locationSettingsAndroidVendors =>
      'На устройствах Samsung уберите Haven из «Спящих приложений» (Обслуживание устройства → Батарея → Ограничения фоновой работы). На Xiaomi включите автозапуск для Haven.';

  @override
  String get locationSettingsIosGuidance =>
      'Пока фоновый обмен включён, Haven поддерживает сеанс геопозиции, чтобы ваши круги продолжали вас видеть.';

  @override
  String get locationSettingsIosIndicatorArrow =>
      'Когда Haven использует ваше местоположение, iOS показывает свою стрелку геопозиции в строке состояния, а затем ещё некоторое время оставляет ту же стрелку рядом с Haven в настройках «Службы геолокации».';

  @override
  String get locationSettingsIosIndicatorBar =>
      'При доступе «Всегда» iOS показывает вверху экрана свою синюю полосу геопозиции, пока Haven использует ваше местоположение.';

  @override
  String get locationDisclosureTitle => 'Обмен вашим местоположением';

  @override
  String get locationDisclosureWhy =>
      'Haven показывает ваше местоположение в реальном времени людям из выбранных вами кругов, а их местоположение показывает вам на карте. Для этого Haven нужно разрешение на доступ к точному местоположению вашего устройства.';

  @override
  String get locationDisclosureHow =>
      'Ваше местоположение сквозно шифруется на вашем устройстве, поэтому прочитать его могут только участники выбранных вами кругов, но не Haven. У Haven нет собственных серверов: ваши зашифрованные обновления проходят через независимые реле, которыми управляют другие люди, — они видят ваш сетевой адрес, но никогда не видят, где вы находитесь. Чтобы отрисовать карту, Haven запрашивает у Stadia Maps участки местности вокруг вас и вашего круга, поэтому Stadia Maps примерно узнаёт, где это, но не узнаёт ни вашего имени, ни вашего ключа, ни того, кто состоит в ваших кругах. Stadia Maps заявляет, что не продаёт и не обменивает персональные данные, не устанавливает cookie на вашем устройстве и хранит серверные журналы около двух недель. Это их собственная политика, и Haven не может обеспечить её соблюдение.';

  @override
  String get locationDisclosureSharing =>
      'Пока Haven открыт и вы состоите в круге, ваше местоположение отправляется автоматически каждые несколько минут. Приостановить обмен нельзя. Чтобы перестать делиться с кругом, покиньте его.';

  @override
  String get locationDisclosureBackgroundAndroid =>
      'Это приложение использует данные о местоположении, чтобы обмен с вашими кругами работал, даже когда приложение закрыто или не используется.';

  @override
  String get locationDisclosureBackgroundIos =>
      'Это приложение использует данные о местоположении, чтобы обмен с вашими кругами работал, даже когда Haven находится в фоне и вы им не пользуетесь. Если выбран доступ к геопозиции «Всегда», после закрытия Haven обмен может возобновиться сам, даже если вы оставались на месте; когда это произойдёт, решает iOS, поэтому возобновление не гарантируется. iOS может запустить Haven, когда вы переместитесь на несколько сотен метров, а также когда обновляет контент приложений в фоне. Если смахнуть Haven, чтобы закрыть его, обмен всё равно может возобновиться сам, но обычно iOS ждёт, пока вы переместитесь на несколько сотен метров. После перезагрузки для этого нужно ещё и разблокировать телефон. Если выбран доступ «При использовании приложения», обмен прекращается после закрытия Haven и не возобновляется, пока вы снова его не откроете.';

  @override
  String get locationDisclosureManage =>
      'Фоновый обмен можно в любой момент отключить в разделе Настройки → Местоположение.';

  @override
  String get locationDisclosureAgree => 'Согласиться';

  @override
  String get locationDisclosureNotNow => 'Не сейчас';

  @override
  String get locationDisclosureUpdateLead =>
      'Фоновый обмен изменился с тех пор, как вы его включили. Теперь Haven может сам возобновить обмен после его остановки — например, после перезагрузки телефона — в случаях, описанных ниже. Если выбрать «Не сейчас», фоновый обмен продолжит работать как прежде, но после остановки не возобновится, пока вы не откроете Haven.';

  @override
  String locationBackgroundAllTimeStep(String optionLabel) {
    return 'Далее на экране, который откроет Android, выберите для Haven вариант доступа к местоположению «$optionLabel», чтобы обмен мог возобновляться сам после перезагрузки телефона, а на Android 14 и более поздних версиях — ещё и после обновления Haven. Если этого не сделать, обмен будет работать до перезагрузки телефона или обновления Haven, а затем остановится и не возобновится, пока вы не откроете Haven.';
  }

  @override
  String get fgsNotificationSharing =>
      'Haven отправляет и получает обновления местоположения и кругов';

  @override
  String get androidResumeNoticeTitle => 'Обмен местоположением остановлен';

  @override
  String get androidResumeNoticeBody =>
      'Нажмите, чтобы открыть Haven и возобновить обмен местоположением с вашими кругами.';

  @override
  String get androidResumeNoticeChannelName => 'Напоминания об обмене';

  @override
  String get fgsNotificationPaused =>
      'Haven приостановлен — откройте приложение, чтобы возобновить обмен';

  @override
  String get fgsNotificationOpen => 'Haven открыт на экране';

  @override
  String get fgsChannelName => 'Обмен местоположением';

  @override
  String get fgsChannelDescription =>
      'Поддерживает обмен вашим зашифрованным местоположением, пока Haven работает в фоне.';

  @override
  String get mapStyleTitle => 'Стиль карты';

  @override
  String get mapStyleMinimalTitle => 'Минимальный';

  @override
  String get mapStyleMinimalSubtitle =>
      'Спокойный, малодетализированный фон, следующий за вашей светлой или тёмной темой';

  @override
  String get mapStyleDetailedTitle => 'Подробный';

  @override
  String get mapStyleDetailedSubtitle => 'Полноцветные улицы, подписи и места';

  @override
  String get mapStyleOutdoorsTitle => 'Природа';

  @override
  String get mapStyleOutdoorsSubtitle => 'Рельеф с тропами и парками';

  @override
  String get mapStylePreviewHeader => 'Предпросмотр';

  @override
  String get mapStylePreviewCity => 'Город';

  @override
  String get mapStylePreviewNature => 'Природа';

  @override
  String mapStylePreviewSemantics(String scene, String style) {
    return 'Предпросмотр карты ($scene): $style';
  }

  @override
  String get aboutTitle => 'О приложении';

  @override
  String get aboutHeroName => 'Haven';

  @override
  String get aboutHeroTagline =>
      'Приватный и устойчивый к цензуре обмен местоположением.';

  @override
  String get aboutLicensesTitle => 'Лицензии открытого кода';

  @override
  String get aboutLicensesLegalese => '© 2026 Haven · MIT License';

  @override
  String get aboutReportMapIssue => 'Сообщить об ошибке на карте';

  @override
  String get aboutSupportOsm => 'Поддержать OpenStreetMap';

  @override
  String get aboutMapAttribution =>
      '© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\nКартографические данные под лицензией ODbL';

  @override
  String get aboutLinkOpenError => 'Не удалось открыть ссылку';

  @override
  String get aboutFooterLicense => 'Распространяется под лицензией MIT License';

  @override
  String aboutFooterVersion(String version) {
    return 'Версия $version';
  }

  @override
  String get relaySettingsBackendCaption =>
      'У Haven нет собственного сервера. Ваши зашифрованные обновления проходят через независимые серверы, которые называют реле: они не могут прочитать ни ваше местоположение, ни ваши сообщения.';

  @override
  String get commonClearAll => 'Очистить всё';

  @override
  String commonMemberCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString участника',
      many: '$countString участников',
      few: '$countString участника',
      one: '$countString участник',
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
  String get circlesTitle => 'Круги';

  @override
  String get circlesRefreshTooltip => 'Обновить круги';

  @override
  String get circlesRequiresIdentity =>
      'Для создания круга сначала нужно настроить личность';

  @override
  String get circlesCreateCta => 'Создать круг';

  @override
  String get circlesYourCircles => 'Ваши круги';

  @override
  String get circlesEmptyTitle => 'Кругов пока нет';

  @override
  String get circlesEmptyMessage =>
      'Создайте круг, чтобы начать делиться местоположением с близкими друзьями и семьёй.';

  @override
  String get circlesSheetEmptyMessage =>
      'Создайте круг, чтобы начать делиться местоположением с доверенными контактами.';

  @override
  String get circlesLoadError => 'Не удалось загрузить круги';

  @override
  String get circlesSelectToView => 'Выберите круг, чтобы увидеть участников';

  @override
  String get circlesNoMembers => 'В этом круге нет участников';

  @override
  String get createCircleTitle => 'Добавить участников';

  @override
  String createCircleSelectedCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'Выбрано ($countString)';
  }

  @override
  String get createCircleEmptyTitle => 'Добавьте участников круга';

  @override
  String get createCircleEmptyMessage =>
      'Найдите по публичному ключу или отсканируйте QR-код, чтобы добавить участников.';

  @override
  String get createCircleNoValidMembers =>
      'Нет подходящих участников для приглашения';

  @override
  String get createCircleNoIdInQr =>
      'В QR-коде не найден действительный публичный ключ';

  @override
  String get memberLookupNotFound =>
      'Аккаунт Haven с этим публичным ключом пока не найден. Если этот человек только что настроил Haven, попробуйте снова через минуту.';

  @override
  String get memberLookupIncomplete =>
      'Не удалось завершить поиск по этому публичному ключу. Проверьте соединение и попробуйте снова.';

  @override
  String get createCircleSomethingWentWrong => 'Что-то пошло не так';

  @override
  String get nameCircleTitle => 'Назовите свой круг';

  @override
  String nameCircleMembersToInvite(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Будет приглашено $countString участника',
      many: 'Будут приглашены $countString участников',
      few: 'Будут приглашены $countString участника',
      one: 'Будет приглашён $countString участник',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleNameLabel => 'Название круга';

  @override
  String get nameCircleNameHint => 'например, Семья, Близкие друзья';

  @override
  String get nameCircleNameEmptyError => 'Пожалуйста, введите название круга';

  @override
  String get nameCircleNameTooLongError =>
      'Название не должно превышать 50 символов';

  @override
  String get nameCircleSharingInfo =>
      'Все в этом круге видят местоположение друг друга, а также публичное имя и фото друг друга. Ваши имя и фото публичны в сети Nostr, они не остаются приватными внутри этого круга. Этот круг остаётся отдельным от любых других, в которых вы состоите, поэтому его участники не видят ни ваших других кругов, ни их состава.';

  @override
  String get nameCircleCreateCta => 'Создать круг';

  @override
  String get nameCircleStageCreatingGroup => 'Создаём защищённую группу...';

  @override
  String get nameCircleStageComplete => 'Готово!';

  @override
  String nameCircleProgressSemantics(String stage) {
    return 'Ход создания: $stage';
  }

  @override
  String nameCirclePercentComplete(int percent) {
    final intl.NumberFormat percentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String percentString = percentNumberFormat.format(percent);

    return 'Выполнено $percentString процентов';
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
          'Круг «$name» создан. Пока отправлено приглашений: $sentString из $totalString. Haven продолжит отправку, но не дольше четырёх дней. Отправка идёт, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если кто-то к этому времени не вступит в круг, удалите этого человека из круга и добавьте снова.',
      many:
          'Круг «$name» создан. Пока отправлено приглашений: $sentString из $totalString. Haven продолжит отправку, но не дольше четырёх дней. Отправка идёт, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если кто-то к этому времени не вступит в круг, удалите этого человека из круга и добавьте снова.',
      few:
          'Круг «$name» создан. Пока отправлено приглашений: $sentString из $totalString. Haven продолжит отправку, но не дольше четырёх дней. Отправка идёт, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если кто-то к этому времени не вступит в круг, удалите этого человека из круга и добавьте снова.',
      one:
          'Круг «$name» создан. Пока отправлено приглашений: $sentString из $totalString. Haven продолжит отправку, но не дольше четырёх дней. Отправка идёт, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если человек к этому времени не вступит в круг, удалите его из круга и добавьте снова.',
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
      other: 'Круг «$name» создан! Отправлено $countString приглашения.',
      many: 'Круг «$name» создан! Отправлено $countString приглашений.',
      few: 'Круг «$name» создан! Отправлено $countString приглашения.',
      one: 'Круг «$name» создан! Отправлено $countString приглашение.',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleIdentityError =>
      'Ошибка личности. Пожалуйста, проверьте настройку личности.';

  @override
  String get nameCircleCreateError =>
      'Не удалось создать круг. Пожалуйста, повторите попытку.';

  @override
  String nameCircleRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'Число кругов, в которых вы можете состоять одновременно: $limitString. Покиньте один из кругов, чтобы освободить место для нового.';
  }

  @override
  String get circleCreateRefusedNoLocationRelay =>
      'Haven не может создать этот круг: все реле, которые он использует для кругов, входят или раньше входили в ваши собственные списки реле, поэтому ни одно из них не годится для нового круга.';

  @override
  String get circleCreateRefusedCircleFull =>
      'Новый круг не получится создать сразу со всеми, кого вы выбрали. Ничего не отправлено, и круг не создан. Возможно, поможет начать с меньшего числа людей.';

  @override
  String get circleCreateRefusedCircleFullOne =>
      'Новый круг не получится создать с этим человеком. Ничего не отправлено, и круг не создан.';

  @override
  String addMemberTitle(String circleName) {
    return 'Добавить в круг «$circleName»';
  }

  @override
  String get addMemberInfo =>
      'Как только человек примет приглашение, он будет видеть местоположение всех участников с этого момента и никогда не увидит ничего отправленного до его вступления. Он также увидит публичные ключи всех, кто уже состоит в этом круге.';

  @override
  String get addMemberAlreadyInCircle => 'Уже в этом круге';

  @override
  String addMemberSendInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Пригласить',
      many: 'Пригласить',
      few: 'Пригласить',
      one: 'Пригласить',
    );
    return '$_temp0';
  }

  @override
  String addMemberSendingInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Приглашаем...',
      many: 'Приглашаем...',
      few: 'Приглашаем...',
      one: 'Приглашаем...',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentToCircle(int count, String circleName) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Отправлено приглашений в круг «$circleName»: $count',
      many: 'Отправлено приглашений в круг «$circleName»: $count',
      few: 'Отправлено приглашений в круг «$circleName»: $count',
      one: 'Отправлено приглашений в круг «$circleName»: $count',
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
          'Пока отправлено приглашений в круг «$circleName»: $sentString из $totalString. Haven продолжит отправку, но не дольше четырёх дней. Отправка идёт, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если кто-то к этому времени не вступит в круг, удалите этого человека из круга и добавьте снова.',
      many:
          'Пока отправлено приглашений в круг «$circleName»: $sentString из $totalString. Haven продолжит отправку, но не дольше четырёх дней. Отправка идёт, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если кто-то к этому времени не вступит в круг, удалите этого человека из круга и добавьте снова.',
      few:
          'Пока отправлено приглашений в круг «$circleName»: $sentString из $totalString. Haven продолжит отправку, но не дольше четырёх дней. Отправка идёт, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если кто-то к этому времени не вступит в круг, удалите этого человека из круга и добавьте снова.',
      one:
          'Пока отправлено приглашений в круг «$circleName»: $sentString из $totalString. Haven продолжит отправку, но не дольше четырёх дней. Отправка идёт, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен. Если человек к этому времени не вступит в круг, удалите его из круга и добавьте снова.',
    );
    return '$_temp0';
  }

  @override
  String addMemberReinviteNeeded(String circleName) {
    return 'Haven не может отправить приглашение в круг «$circleName». Удалите этого человека и добавьте его снова.';
  }

  @override
  String get memberCannotReceiveInvitations =>
      'Haven не может пригласить всех выбранных вами людей: не удалось найти, куда отправить как минимум одно из приглашений. Попросите выбранных вами людей проверить, может ли их приложение получать приглашения, а затем попробуйте снова.';

  @override
  String get addMemberCircleFull =>
      'В этом круге нет места для этого человека, поэтому никто не добавлен.';

  @override
  String get addMemberCircleFullSeveral =>
      'Этот круг не может принять всех, кого вы выбрали, поэтому никто не добавлен. Меньшее число людей, возможно, поместится.';

  @override
  String get missedInvitationsShowWho => 'Показать, кому';

  @override
  String missedInvitationsTitle(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Кому не отправлено приглашение',
      many: 'Кому не отправлено приглашение',
      few: 'Кому не отправлено приглашение',
      one: 'Кому не отправлено приглашение',
    );
    return '$_temp0';
  }

  @override
  String get addMemberError =>
      'Не удалось добавить участника. Пожалуйста, повторите попытку.';

  @override
  String get qrScannerTitle => 'Сканировать QR-код';

  @override
  String get qrScannerToggleFlash => 'Включить вспышку';

  @override
  String get qrScannerSwitchCamera => 'Сменить камеру';

  @override
  String get qrScannerInstruction => 'Наведите рамку на QR-код';

  @override
  String get qrScannerScanning => 'Сканирование...';

  @override
  String get qrScannerCameraDenied =>
      'Haven нужен доступ к камере, чтобы сканировать QR-код. Его можно разрешить в Настройках.';

  @override
  String get qrScannerCameraUnavailable => 'Камера сейчас недоступна.';

  @override
  String get circleMemberNoRecentLocation => 'Нет недавнего местоположения';

  @override
  String get circleMemberRemoveTooltip => 'Удалить из круга';

  @override
  String circleMemberRemoveDialogTitle(String name) {
    return 'Удалить участника $name из круга?';
  }

  @override
  String get circleMemberRemoveDialogBody =>
      'Читать новое в этом круге этот человек перестанет, как только остальные участники получат обновление: обычно на это уходит несколько минут, а для тех, кто в этот момент был не в сети, дольше. То, что он уже получил, останется на его телефоне. Чтобы это отменить, придётся пригласить человека заново.';

  @override
  String get circleMemberRemoveConfirm => 'Удалить';

  @override
  String circleMemberRemoveInProgress(String name) {
    return 'Удаляем участника $name…';
  }

  @override
  String circleMemberRemoveSuccess(String name) {
    return '$name больше не в круге';
  }

  @override
  String circleMemberRemoveError(String name) {
    return 'Не удалось удалить участника $name. Ничего не изменилось — проверьте соединение и попробуйте снова.';
  }

  @override
  String circleMemberRemoveAwaitingAnnouncement(String name) {
    return 'Всё ещё удаляем участника $name: ждём подтверждения от реле. Пока это не завершится, в этом круге ничего не передаётся.';
  }

  @override
  String get circleMemberAdmin => 'Админ';

  @override
  String get circleMemberHintNoLocation => 'местоположение недоступно';

  @override
  String get circleMemberHintMember => 'участник';

  @override
  String get circleMemberHintTapToCenter =>
      'нажмите, чтобы центрировать карту на их местоположении';

  @override
  String get pendingMemberRetryTooltip => 'Повторить проверку';

  @override
  String get pendingMemberRemoveTooltip => 'Убрать из списка';

  @override
  String get pendingMemberValidating => 'Проверка';

  @override
  String get pendingMemberValid => 'Подходит';

  @override
  String get pendingMemberWarning => 'Предупреждение';

  @override
  String get pendingMemberCheckingAvailability => 'Проверяем доступность...';

  @override
  String get pendingMemberReadyToInvite => 'Готово к приглашению';

  @override
  String get pendingMemberNeedsUpdate => 'Требуется обновить или открыть Haven';

  @override
  String get memberKeyPackageStale =>
      'Haven сейчас не может пригласить этого человека. Попросите его открыть Haven, а затем повторите попытку.';

  @override
  String get memberSearchHint => 'Введите публичный ключ...';

  @override
  String get memberSearchPasteTooltip => 'Вставить из буфера обмена';

  @override
  String get memberSearchAddTooltip => 'Добавить участника';

  @override
  String get memberSearchScanTooltip => 'Сканировать QR-код';

  @override
  String get memberSearchHelper =>
      'Попросите у контактов их публичный ключ или QR-код';

  @override
  String get memberSearchNoValidId => 'Действительный публичный ключ не найден';

  @override
  String get memberSearchAlreadyAdded => 'Участник уже добавлен';

  @override
  String get memberPickerSectionRoster => 'Участники ваших кругов';

  @override
  String get memberPickerTierRoster => 'Состоит в ваших кругах';

  @override
  String get memberPickerNoMatches => 'В ваших кругах совпадений нет';

  @override
  String get memberPickerLoading => 'Читаем списки участников ваших кругов';

  @override
  String get memberPickerDirectoryUnavailable =>
      'Сейчас не удалось прочитать списки участников ваших кругов';

  @override
  String memberPickerMatchesAnnouncement(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'Совпадений: $countString';
  }

  @override
  String get memberPickerReasonSelf => 'Это ваш собственный публичный ключ';

  @override
  String get memberPickerReadPublicKey => 'Озвучить публичный ключ';

  @override
  String get memberPickerSectionRecent => 'Недавно в ваших кругах';

  @override
  String get memberPickerTierRecent => 'Недавно в ваших кругах';

  @override
  String get memberPickerNicknameNote =>
      'Ваш псевдоним для этого человека, а не его публичное имя';

  @override
  String memberPickerCollisionCircleLabel(String circleName) {
    return 'В круге «$circleName»';
  }

  @override
  String get memberPickerStrangerLookingUp => 'Ищем опубликованный профиль…';

  @override
  String get memberPickerStrangerNotFound => 'Опубликованное имя не найдено';

  @override
  String memberPickerStrangerFoundAnnouncement(String name) {
    return 'Опубликованное имя: $name';
  }

  @override
  String selectedMembersMore(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '+ещё $countString';
  }

  @override
  String get invitationCardHeading => 'Приглашение в круг';

  @override
  String invitationCardSemantics(String inviter) {
    return 'Приглашение вступить в круг. Вас приглашает $inviter';
  }

  @override
  String invitationCardInvitedBySemantics(String inviter) {
    return 'Приглашение от публичного ключа $inviter';
  }

  @override
  String invitationCardInvitedBy(String inviter) {
    return 'Приглашает: $inviter';
  }

  @override
  String get invitationCardNicknameNote =>
      'Ваш псевдоним для этого человека, а не его публичное имя';

  @override
  String get invitationCardJustNow => 'Только что';

  @override
  String invitationCardDaysAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}d назад';
  }

  @override
  String invitationCardHoursAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}h назад';
  }

  @override
  String invitationCardMinutesAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}m назад';
  }

  @override
  String get invitationCardDecline => 'Отклонить';

  @override
  String get invitationCardAccept => 'Принять';

  @override
  String get invitationAcceptedSnack => 'Приглашение принято';

  @override
  String get invitationDeclinedSnack => 'Приглашение отклонено';

  @override
  String get invitationAcceptError =>
      'Не удалось принять приглашение. Пожалуйста, повторите попытку.';

  @override
  String invitationNeedsNewInviteError(String name) {
    return 'Это приглашение больше нельзя использовать. Попросите $name пригласить вас снова. Возможно, этому человеку сначала нужно обновить Haven.';
  }

  @override
  String get rejoinDialogTitle => 'Снова вступить в этот круг?';

  @override
  String rejoinDialogBody(String inviterName, String circleName) {
    return '$inviterName приглашает вас в круг «$circleName», который уже есть на этом телефоне. Так бывает, если вас удалили из круга, а потом пригласили снова. Если вступить снова, копия круга на этом телефоне будет заменена. «Отклонить» навсегда закрывает это приглашение, а «Отмена» сохраняет его на потом.';
  }

  @override
  String rejoinDialogBodyUnnamed(String circleName) {
    return 'Вас пригласили в круг «$circleName», который уже есть на этом телефоне. Так бывает, если вас удалили из круга, а потом пригласили снова. Если вступить снова, копия круга на этом телефоне будет заменена. «Отклонить» навсегда закрывает это приглашение, а «Отмена» сохраняет его на потом.';
  }

  @override
  String get rejoinDialogConfirm => 'Вступить снова';

  @override
  String invitationRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'Число кругов, в которых вы можете состоять одновременно: $limitString. Покиньте один из кругов, и тогда вы сможете принять это приглашение.';
  }

  @override
  String get invitationOwnChangeUnresolvedError =>
      'Это приглашение пока нельзя принять. Изменение, которое этот телефон внёс в круг, всё ещё ждёт подтверждения от реле. Приглашение сохранено. Вы можете принять его позже.';

  @override
  String get invitationDeclineError =>
      'Не удалось отклонить приглашение. Пожалуйста, повторите попытку.';

  @override
  String get circleSelectorLabel => 'Выбор круга';

  @override
  String get circleSelectorPlaceholder => 'Выберите круг';

  @override
  String get circleSelectorNewCircle => 'Новый круг';

  @override
  String get circleSelectorLoadError => 'Не удалось загрузить круги';

  @override
  String get circleSelectorStillLoading => 'Ещё загружается…';

  @override
  String get circleSelectorExpandedAnnouncement => 'Список кругов развёрнут';

  @override
  String get circleSelectorCollapsedAnnouncement => 'Список кругов свёрнут';

  @override
  String get circleDetailsButtonTooltip => 'Сведения о круге';

  @override
  String get circleDetailsTitle => 'Сведения о круге';

  @override
  String circleDetailsMembersWithEpoch(String members, int epoch) {
    final intl.NumberFormat epochNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String epochString = epochNumberFormat.format(epoch);

    return '$members · эпоха $epochString';
  }

  @override
  String circleDetailsMetaWithExpiry(String meta, String expiry) {
    return '$meta · срок $expiry';
  }

  @override
  String circleDetailsExpiryMinutesShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString мин',
      many: '$countString мин',
      few: '$countString мин',
      one: '$countString мин',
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
      other: '$countString сек',
      many: '$countString сек',
      few: '$countString сек',
      one: '$countString сек',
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
      other: 'примерно через $countString минуты',
      many: 'примерно через $countString минут',
      few: 'примерно через $countString минуты',
      one: 'примерно через $countString минуту',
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
      other: 'через $countString секунды',
      many: 'через $countString секунд',
      few: 'через $countString секунды',
      one: 'через $countString секунду',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySemantics(String meta, String expiry) {
    return '$meta. Haven просит реле $expiry удалять обновления местоположения, которые вы отправляете в этот круг.';
  }

  @override
  String get circleDetailsRelaysHeading => 'Реле для этого круга';

  @override
  String get circleDetailsNoRelays => '(не указаны)';

  @override
  String get circleDetailsRelaysNote =>
      'Через эти реле проходят зашифрованные обновления круга. Их набор задан при создании круга, и изменить его в Haven пока нельзя; правки вашего списка реле на него не влияют.';

  @override
  String get circleDetailsAddMember => 'Добавить участника';

  @override
  String get circleDetailsLeaveCircle => 'Покинуть круг';

  @override
  String get circleDetailsLeavingInProgress => 'Покидаем круг…';

  @override
  String get leaveCircleDialogTitle => 'Покинуть круг';

  @override
  String get leaveCircleDialogBody =>
      'Покинуть этот круг? Вы перестанете отправлять своё местоположение его участникам и перестанете видеть их местоположение. Последняя отправленная вами точка останется на их телефонах до суток. Отменить это нельзя: чтобы вернуться, вам понадобится новое приглашение.';

  @override
  String get leaveDisbandedCircleDialogBody =>
      'Этот круг закрыт, поэтому в нём больше ничего не передаётся. Если покинуть его, он будет удалён с этого телефона.';

  @override
  String get leaveRemovedCircleDialogBody =>
      'Вы больше не состоите в этом круге, поэтому обмена с ним нет. Покинув круг, вы удалите его с этого телефона.';

  @override
  String get leaveCircleDialogAdminNote =>
      'Вы админ этого круга. Прежде чем вы его покинете, Haven попытается сделать админом другого участника, чтобы круг продолжал работать.';

  @override
  String get leaveCircleConfirm => 'Покинуть';

  @override
  String get leaveCircleIdentityUnavailable => 'Личность недоступна';

  @override
  String get leaveCircleSuccess => 'Вы покинули круг';

  @override
  String get leaveCircleError => 'Не удалось покинуть круг';

  @override
  String get legacyCircleRecreateCta => 'Создать круг заново';

  @override
  String get storageResetTitle => 'Haven обновлён';

  @override
  String get storageResetKept =>
      'Ваша личность не изменилась, а уже опубликованный вами публичный профиль остаётся прежним.';

  @override
  String get storageResetLost =>
      'Для перехода на новый механизм шифрования Haven круги, созданные до этого обновления, удалены. Создайте их заново и снова пригласите участников. Также удалены псевдонимы, которые вы дали людям до этого обновления, и изменения профиля, сохранение которых к тому моменту не завершилось.';

  @override
  String get storageResetRelays =>
      'Это обновление сбросило настройки реле к значениям Haven по умолчанию. Они не будут опубликованы, пока вы не продолжите или не вернётесь из настроек реле, поэтому сначала можно добавить свои реле.';

  @override
  String get storageResetContinue => 'Продолжить';

  @override
  String get storageResetOpenRelaySettings => 'Настройки реле';

  @override
  String get storageResetAcknowledgeFailed =>
      'Haven не удалось сохранить ваш ответ. Пока он не сохранён, Haven не будет публиковать ваши настройки реле и ключ приглашения, а без них пригласить вас никто не сможет. Повторите попытку — иначе Haven спросит снова при следующем запуске.';

  @override
  String get circlesPanelCollapsedAnnouncement => 'Панель кругов свёрнута';

  @override
  String get circlesPanelExpandedAnnouncement => 'Панель кругов развёрнута';

  @override
  String get circlesPanelSlightlyOpenAnnouncement => 'Панель кругов приоткрыта';

  @override
  String get circlesPanelHalfOpenAnnouncement =>
      'Панель кругов открыта наполовину';

  @override
  String get circleMemberAnnouncementSelf => 'вы';

  @override
  String get circleMemberAnnouncementFallback => 'участник';

  @override
  String get invitationsRefreshTooltip => 'Обновить приглашения';

  @override
  String get invitationsLoadError => 'Не удалось загрузить приглашения';

  @override
  String invitationsNoticeRefused(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '$countString входящего реле не дало Haven прочитать ваши приглашения, поэтому приглашение, отправленное только на эти реле, до вас не дойдёт. В настройках реле удалите их или добавьте другое реле.',
      many:
          '$countString входящих реле не дали Haven прочитать ваши приглашения, поэтому приглашение, отправленное только на эти реле, до вас не дойдёт. В настройках реле удалите их или добавьте другое реле.',
      few:
          '$countString входящих реле не дали Haven прочитать ваши приглашения, поэтому приглашение, отправленное только на эти реле, до вас не дойдёт. В настройках реле удалите их или добавьте другое реле.',
      one:
          '$countString входящее реле не дало Haven прочитать ваши приглашения, поэтому приглашение, отправленное только туда, до вас не дойдёт. В настройках реле удалите его или добавьте другое реле.',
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
          'Пришло $countString приглашения, но сохранить их на этом устройстве не удалось.',
      many:
          'Пришло $countString приглашений, но сохранить их на этом устройстве не удалось.',
      few:
          'Пришло $countString приглашения, но сохранить их на этом устройстве не удалось.',
      one:
          'Пришло $countString приглашение, но сохранить на этом устройстве не удалось.',
    );
    return '$_temp0';
  }

  @override
  String get invitationsNoticeOffline =>
      'Haven не удалось связаться с вашими входящими реле, поэтому новые приглашения пока не появятся.';

  @override
  String get invitationsNoticeIncomplete =>
      'Haven не удалось до конца проверить все ваши входящие реле, поэтому некоторые приглашения могут пока не отображаться.';

  @override
  String get invitationsNoticeOpenRelaySettings => 'Настройки реле';

  @override
  String get invitationsEmptyTitle => 'Нет приглашений';

  @override
  String get invitationsEmptyMessage =>
      'Когда кто-то пригласит вас в круг, приглашение появится здесь.';

  @override
  String get refreshRingSemanticNoInbox =>
      'Входящие реле не настроены, открывает настройки реле';

  @override
  String refreshRingSemanticChecking(int checked, int total) {
    final intl.NumberFormat checkedNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String checkedString = checkedNumberFormat.format(checked);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Проверено $checkedString из $totalString реле';
  }

  @override
  String refreshRingSemanticInboxAll(int total) {
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    String _temp0 = intl.Intl.pluralLogic(
      total,
      locale: localeName,
      other: 'Приглашения проверены на всех реле: $totalString',
      many: 'Приглашения проверены на всех реле: $totalString',
      few: 'Приглашения проверены на всех реле: $totalString',
      one: 'Приглашения проверены на всех реле: $totalString',
    );
    return '$_temp0';
  }

  @override
  String get refreshRingSemanticInboxNone =>
      'Не удалось проверить приглашения ни на одном реле';

  @override
  String refreshRingSemanticInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Приглашения проверены на $okString из $totalString реле';
  }

  @override
  String get refreshRingAnnouncementChecking => 'Проверка реле';

  @override
  String get refreshRingAnnouncementInboxAll =>
      'Приглашения проверены на всех реле';

  @override
  String refreshRingAnnouncementInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Приглашения проверены на $okString из $totalString реле';
  }

  @override
  String get refreshRingAnnouncementInboxNone =>
      'Не удалось проверить приглашения ни на одном реле';

  @override
  String get refreshRingAnnouncementNoInbox => 'Входящие реле не настроены';

  @override
  String get identityTitle => 'Личность';

  @override
  String get identityLoadError =>
      'Не удалось загрузить вашу личность. Пожалуйста, повторите попытку.';

  @override
  String get identityMissingTitle => 'Нет личности';

  @override
  String get identityMissingMessage =>
      'Ваша личность исчезла. Создайте новую, чтобы продолжить пользоваться Haven.';

  @override
  String get identitySetUpCta => 'Настроить личность';

  @override
  String get identityUnreadableTitle => 'Личность пока недоступна';

  @override
  String get identityUnreadableMessage =>
      'Haven сейчас не может прочитать вашу личность на этом телефоне. Это не значит, что она исчезла: Haven продолжает попытки и покажет её здесь, как только её удастся прочитать.';

  @override
  String get identityPublicKeyQrTitle => 'QR публичного ключа';

  @override
  String get identityPublicKeyQrSubtitle => 'Как вас приглашают в круги';

  @override
  String get identityAdvancedTitle => 'Дополнительно';

  @override
  String get identityAdvancedSubtitle =>
      'Публичный ключ, секретный ключ, удаление';

  @override
  String get profileIsPublicNoticeTitle => 'Профиль публичен';

  @override
  String get profileIsPublicNoticeBody =>
      'Ваше отображаемое имя и фото видны любому в сети Nostr, а не только участникам ваших кругов. Делитесь только тем, что готовы сделать публичным.';

  @override
  String get identityAdvancedExportError =>
      'Не удалось экспортировать секретный ключ. Пожалуйста, повторите попытку.';

  @override
  String get identityAdvancedDeleteTitle => 'Удалить личность?';

  @override
  String get identityAdvancedDeleteBody =>
      'Это удалит с этого телефона вашу личность и все данные кругов. Всё, что уже опубликовано под ней, останется на своих местах: имя и ключи — на тех реле, где они есть, а фотография — на каждом хостинге изображений, куда её загрузили. Убедитесь, что вы сохранили резервную копию секретного ключа, если хотите восстановить личность.';

  @override
  String get identityAdvancedDeleteConfirm => 'Удалить';

  @override
  String get identityAdvancedDeletedSnack => 'Личность удалена';

  @override
  String get identityAdvancedDeleteError =>
      'Не удалось удалить личность. Пожалуйста, повторите попытку.';

  @override
  String get identityAdvancedDeletingProgress => 'Удаляем вашу личность…';

  @override
  String identityAdvancedCopiedToClipboard(String label) {
    return '$label скопировано в буфер обмена';
  }

  @override
  String get identityAdvancedSecretCopiedWarning =>
      'Секретный ключ скопирован. Внимание: другие приложения могут читать ваш буфер обмена. Вставьте его в безопасное место и очистите буфер обмена.';

  @override
  String get identityAdvancedMissingBody => 'Личность не настроена.';

  @override
  String get identityAdvancedPublicKeyLabel => 'Публичный ключ';

  @override
  String get identityAdvancedPublicKeyHexLabel => 'Публичный ключ (hex)';

  @override
  String get identityAdvancedCopyValue => 'Публичный ключ';

  @override
  String get identityAdvancedCopyPublicKeyTooltip =>
      'Скопировать публичный ключ';

  @override
  String get identityAdvancedCopyHexTooltip => 'Скопировать hex';

  @override
  String get identityAdvancedSecretKeyTitle => 'Секретный ключ';

  @override
  String get identityAdvancedSecretKeyWarning =>
      'Ваш секретный ключ даёт полный доступ к вашей личности. Никогда никому его не сообщайте.';

  @override
  String get identityAdvancedRevealSecretKey => 'Показать секретный ключ';

  @override
  String get identityAdvancedHideSecretKey => 'Скрыть секретный ключ';

  @override
  String get identityAdvancedCopySecretKeyTooltip =>
      'Скопировать секретный ключ';

  @override
  String get identityAdvancedDeleteIdentityCta => 'Удалить личность';

  @override
  String get qrCodeLoadError =>
      'Не удалось загрузить ваш публичный ключ. Пожалуйста, повторите попытку.';

  @override
  String get qrCodeYourPublicKeyLabel => 'Ваш публичный ключ';

  @override
  String get qrCodeWhatIsThisTitle => 'Что это?';

  @override
  String get qrCodeExplainerKeys =>
      'Haven работает на Nostr — открытой сети, за которой нет ни компании, ни аккаунта, ни регистрации. Ваша личность — это всего лишь пара ключей: секретный ключ, который держите только вы, и этот публичный ключ, созданный из него.';

  @override
  String get qrCodeExplainerUsername =>
      'Ваш публичный ключ работает как имя пользователя, которым безопасно делиться. Люди сканируют этот код или вставляют ваш публичный ключ, чтобы пригласить вас в круг. По нему нельзя узнать, где вы находитесь. Ваше отображаемое имя и фото и так публичны, поэтому этот код ничего к ним не добавляет.';

  @override
  String get displayNameCardTitle => 'Отображаемое имя';

  @override
  String get displayNameCardLoadError =>
      'Не удалось загрузить ваше отображаемое имя. Повторите попытку позже.';

  @override
  String get displayNameCardHint => 'Введите ваше отображаемое имя';

  @override
  String get displayNameCardSavedLabel => 'Отображаемое имя сохранено';

  @override
  String get displayNameCardSaveLabel => 'Сохранить отображаемое имя';

  @override
  String get displayNameCardSavingLabel => 'Сохраняем отображаемое имя';

  @override
  String get displayNameCardRetryLabel => 'Сохранить не удалось. Повторить';

  @override
  String get displayNameCardSavedAnnouncement => 'Отображаемое имя сохранено';

  @override
  String get displayNameCardSaveFailedAnnouncement =>
      'Сохранить не удалось, попробуйте снова';

  @override
  String get npubQrCopiedSnack => 'Публичный ключ скопирован в буфер обмена';

  @override
  String get npubQrCopyButton => 'Скопировать публичный ключ';

  @override
  String get circleMemberPublicKeyCopied =>
      'Публичный ключ скопирован в буфер обмена';

  @override
  String get circleMemberCopyPublicKeyHint => 'Скопировать публичный ключ';

  @override
  String get circleMemberSetNicknameMenuItem => 'Задать псевдоним';

  @override
  String get circleMemberCopyPublicKeyMenuItem => 'Скопировать публичный ключ';

  @override
  String get memberProfileRefreshErrorGeneric =>
      'Не удалось обновить профили. Пожалуйста, повторите попытку.';

  @override
  String get memberDetailSheetTitle => 'Сведения об участнике';

  @override
  String get memberNicknameSheetHint => 'Введите псевдоним';

  @override
  String get memberNicknameSheetLabel => 'Псевдоним';

  @override
  String get memberNicknameSheetSave => 'Сохранить псевдоним';

  @override
  String get memberNicknameSheetClear => 'Убрать псевдоним';

  @override
  String get memberNicknameSheetSavedAnnouncement => 'Псевдоним сохранён';

  @override
  String get memberNicknameSheetClearedAnnouncement => 'Псевдоним убран';

  @override
  String get memberNicknameSheetSavedLabel => 'Псевдоним сохранён';

  @override
  String get memberNicknameSheetNoneLabel => 'Псевдоним не задан';

  @override
  String get memberNicknameSheetSavingLabel => 'Сохраняем псевдоним';

  @override
  String get memberNicknameSheetRetryLabel =>
      'Псевдоним не сохранён. Повторить';

  @override
  String get memberNicknameSheetSaveFailedAnnouncement =>
      'Псевдоним не сохранён, попробуйте снова';

  @override
  String get npubQrScanLabel => 'Отсканируйте, чтобы добавить меня';

  @override
  String get npubQrSemanticsLabel => 'QR-код вашего публичного ключа';

  @override
  String get photoHeaderRemoveTitle => 'Удалить фото профиля?';

  @override
  String get photoHeaderRemoveBody =>
      'Это уберёт ваше фото из вашего публичного профиля. Файл изображения останется на каждом сервере, куда его загрузили, а копии, которые уже скачали другие, останутся у них.';

  @override
  String get photoHeaderEditPhoto => 'Изменить фото';

  @override
  String get photoHeaderRemove => 'Удалить';

  @override
  String get photoHeaderViewPhotoSemantics => 'Посмотреть фото профиля';

  @override
  String get photoHeaderAddPhotoSemantics => 'Добавить фото профиля';

  @override
  String get photoHeaderChangePhotoSemantics => 'Изменить фото профиля';

  @override
  String get avatarPickerPhotoUpdatedAnnouncement => 'Фото обновлено.';

  @override
  String get avatarPickerPhotoRemoved => 'Фото удалено.';

  @override
  String get avatarPickerRemoveError =>
      'Не удалось удалить ваше фото. Пожалуйста, повторите попытку.';

  @override
  String get avatarPickerUpdateError =>
      'Не удалось обновить ваше фото. Пожалуйста, повторите попытку.';

  @override
  String get avatarPickerCropTitle => 'Обрезать фото';

  @override
  String get avatarPickerCropDone => 'Готово';

  @override
  String get avatarPickerCropCancel => 'Отмена';

  @override
  String get avatarFullscreenClose => 'Закрыть';

  @override
  String get avatarFullscreenSemantics => 'Фото профиля, во весь экран';

  @override
  String get avatarFullscreenLoadError => 'Не удалось загрузить фото';

  @override
  String get mapLocationOffMessage =>
      'Включите местоположение, чтобы видеть себя и свои круги на карте.';

  @override
  String get mapGettingLocation => 'Определяем местоположение...';

  @override
  String get mapLocationOffTitle => 'Местоположение выключено';

  @override
  String get mapLocationErrorTitle => 'Ошибка местоположения';

  @override
  String get mapLocationUnavailable => 'Местоположение временно недоступно';

  @override
  String get mapLocationNoPermissionTitle =>
      'У Haven нет доступа к местоположению';

  @override
  String get mapLocationSharingStoppedServiceOff =>
      'На этом устройстве выключено местоположение, поэтому Haven перестал делиться им с вашими кругами. Включите местоположение, чтобы возобновить обмен.';

  @override
  String get mapLocationSharingStoppedPermission =>
      'Haven больше не может использовать ваше местоположение, поэтому перестал делиться им с вашими кругами. Разрешите доступ, чтобы возобновить обмен.';

  @override
  String get mapLocationSharingStoppedPermissionSettings =>
      'В системных настройках у Haven отключён доступ к местоположению, поэтому обмен прекратился. Разрешите доступ там, чтобы возобновить его.';

  @override
  String get mapLocationSharingStoppedBoth =>
      'Haven перестал делиться вашим местоположением. Включите местоположение на этом устройстве и разрешите Haven доступ к нему.';

  @override
  String get mapLocationSharingStoppedUnknown =>
      'Haven перестал получать ваше местоположение, поэтому обмен прекратился. Проверьте, включено ли местоположение и разрешён ли Haven доступ к нему.';

  @override
  String get mapLocationAccessRestoredAnnouncement =>
      'Доступ к местоположению восстановлен. Haven снова делится им с вашими кругами.';

  @override
  String get clockSkewTitle => 'Часы этого телефона идут неверно';

  @override
  String get clockSkewBodyRejected =>
      'Реле отклоняют метку времени, которую этот телефон ставит на то, что отправляет Haven. Поэтому ваше местоположение может не доходить до ваших кругов, а другие люди, возможно, не смогут вас пригласить. Включите в системных настройках автоматическую установку даты и времени, чтобы это исправить.';

  @override
  String get clockSkewBodyBehind =>
      'Этот телефон отстаёт по времени от остальных участников ваших кругов: обновления местоположения отправляются, но их срок жизни истекает слишком рано, и участники ваших кругов могут пропустить часть из них или все. Включите в системных настройках автоматическую установку даты и времени, чтобы это исправить.';

  @override
  String get clockSkewResolvedAnnouncement => 'Проблемы с часами больше нет.';

  @override
  String get clockSkewTitleDisagreement =>
      'В одном из ваших кругов чьи-то часы идут неверно';

  @override
  String get clockSkewBodyDisagreement =>
      'Часы этого телефона и часы другого участника расходятся на две минуты или больше. Если неверно идут часы именно этого телефона, у местоположений, которые он отправляет, срок жизни может истечь раньше, чем их успеют увидеть. Включите в системных настройках автоматическую установку даты и времени, чтобы убедиться, что дело не в этом телефоне.';

  @override
  String get clockSkewDisagreementResolvedAnnouncement =>
      'Предупреждение о часах исчезло.';

  @override
  String get sharingHealthTitleStopped => 'Обмен местоположением прекратился';

  @override
  String get sharingHealthTitleNotSending =>
      'Ваше местоположение не отправляется';

  @override
  String get sharingHealthTitleNotReceiving =>
      'Вы не получаете местоположения участников';

  @override
  String sharingHealthNoUpdatesMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Нет обновлений уже примерно $countString минуты',
      many: 'Нет обновлений уже примерно $countString минут',
      few: 'Нет обновлений уже примерно $countString минуты',
      one: 'Нет обновлений уже примерно $countString минуту',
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
      other: 'Нет обновлений уже примерно $countString часа',
      many: 'Нет обновлений уже примерно $countString часов',
      few: 'Нет обновлений уже примерно $countString часа',
      one: 'Нет обновлений уже примерно $countString час',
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
      other: 'Нет обновлений уже примерно $countString дня',
      many: 'Нет обновлений уже примерно $countString дней',
      few: 'Нет обновлений уже примерно $countString дня',
      one: 'Нет обновлений уже примерно $countString день',
    );
    return '$_temp0';
  }

  @override
  String get sharingHealthRepairAction => 'Исправить';

  @override
  String get sharingHealthRepairScheduled =>
      'Haven исправит этот круг, когда другие изменения в нём перестанут поступать. Остальные участники подхватят исправление, когда его получат их телефоны.';

  @override
  String get sharingHealthRepairNothingToDo =>
      'Сейчас исправлять нечего. Haven продолжит попытки.';

  @override
  String get sharingHealthRepairUnresolvedAnnouncement =>
      'Обмен местоположением всё ещё не работает.';

  @override
  String get sharingHealthResumedAnnouncement =>
      'Обмен местоположением снова работает.';

  @override
  String get sharingHealthTitleQuarantined =>
      'Haven сейчас не может открыть этот круг';

  @override
  String get sharingHealthBodyQuarantined =>
      'Не удалось загрузить этот круг на этом телефоне. Круг по-прежнему на месте.';

  @override
  String get sharingHealthTitleDisbanded => 'Этот круг закрыт';

  @override
  String get sharingHealthBodyDisbanded =>
      'Круг закрыт одним из админов, поэтому в нём больше ничего не передаётся. Покиньте его, чтобы удалить с этого телефона.';

  @override
  String get sharingHealthTitleRemoved => 'Вы больше не состоите в этом круге';

  @override
  String get sharingHealthBodyRemoved =>
      'Обмена с этим кругом больше нет. Если вас пригласят снова, круг вернётся, когда вы примете приглашение. Покиньте его, чтобы удалить с этого телефона.';

  @override
  String get sharingHealthQuarantineRetryHint =>
      'Повторяет попытку загрузить этот круг';

  @override
  String get sharingHealthQuarantineRetryFailedAnnouncement =>
      'Haven по-прежнему не может открыть этот круг.';

  @override
  String get sharingHealthTitleUnrecoverable =>
      'Круг перестал работать на этом телефоне';

  @override
  String get sharingHealthBodyUnrecoverable =>
      'Haven больше не может ни отправлять, ни получать обновления этого круга на этом телефоне. Попросите одного из админов круга удалить вас и снова добавить. Если никто не может, создайте новый круг с теми же людьми.';

  @override
  String get sharingHealthTitleStalled =>
      'Haven не может прочитать обновления этого круга';

  @override
  String get sharingHealthBodyStalled =>
      'Похоже, этот телефон пропустил изменение в круге, а найти его на реле не удалось. Попросите одного из админов круга удалить вас и снова добавить. Если никто не может, создайте новый круг с теми же людьми.';

  @override
  String get sharingHealthTitlePaused =>
      'Haven приостановил обмен с этим кругом';

  @override
  String get sharingHealthBodyCollision =>
      'Haven обнаружил проблему с этим кругом на этом телефоне и прекратил обмен с ним, чтобы ваше местоположение оставалось приватным. Исправить это можно, только покинув круг. Чтобы снова вступить в него, понадобится новое приглашение.';

  @override
  String get sharingHealthBodyCannotCheck =>
      'Haven не смог проверить этот круг на этом телефоне, поэтому приостановил обмен с ним, чтобы ваше местоположение оставалось приватным. Haven сам проверит его ещё раз.';

  @override
  String get sharingHealthTitleLeaving => 'Вы покидаете этот круг';

  @override
  String get sharingHealthBodyLeaving =>
      'Пока Haven завершает выход из круга, в этот круг ничего не отправляется. Это может занять около суток. Когда выход завершится, круг исчезнет с этого телефона.';

  @override
  String get sharingHealthBodyRemovalUnmade =>
      'Запрошенное вами удаление не выполнено, поэтому Haven приостановил отправку вашего местоположения в этот круг, чтобы его не увидел никто из тех, кого вы пытались удалить.';

  @override
  String get sharingHealthBodyRemovalUnmadeNoNotice =>
      'Запрошенное вами удаление не выполнено, поэтому Haven приостановил отправку вашего местоположения в этот круг, чтобы его не увидел никто из тех, кого вы пытались удалить. Откройте список участников, чтобы увидеть, кто всё ещё в круге.';

  @override
  String get sharingHealthBodyDepartureDue =>
      'Кто-то покинул этот круг, но выход из него ещё не завершён. Пока этого не произойдёт, Haven не отправляет ваше местоположение в этот круг.';

  @override
  String get sharingHealthTitleBackgroundPaused =>
      'Фоновый обмен для этого круга приостановлен';

  @override
  String get sharingHealthBodyAwaitsForeground =>
      'Реле этого круга изменились, пока Haven работал в фоне. Haven завершает переход на новые реле, пока приложение открыто, или в фоне, если Haven разрешено самостоятельно возобновлять обмен. До тех пор фоновый обмен с этим кругом не работает.';

  @override
  String get sharingHealthBodyAwaitingRelays =>
      'Изменение в этом круге ждёт подтверждения от реле. До тех пор Haven не отправляет ваше местоположение в этот круг и не показывает новые местоположения его участников. Haven продолжает попытки, пока приложение открыто, а также в фоне, если Haven разрешено самостоятельно возобновлять обмен.';

  @override
  String get sharingHealthTitleRelaysRequireAuth =>
      'Реле этого круга не принимают сообщения Haven';

  @override
  String get sharingHealthBodyRelaysRequireAuth =>
      'Реле этого круга принимают сообщения только от приложений, которые выполняют на них вход. Haven не выполняет вход, когда отправляет сообщения круга, потому что иначе реле узнали бы, кто отправляет эти сообщения. Поэтому ваше местоположение и ваши изменения не могут дойти до этого круга. Чтобы и дальше делиться местоположением с этими людьми, создайте новый круг.';

  @override
  String get sharingHealthBodyAcknowledged =>
      'Реле приняло изменение в этом круге, и Haven его завершает. Пока Haven не закончит, обновления этого круга ожидают.';

  @override
  String get sharingHealthBodyStagedWithoutRecord =>
      'Изменение в этом круге не удалось сохранить, поэтому оно не отправлено. Haven уладит это самое позднее при следующем запуске, а до тех пор обновления этого круга ожидают.';

  @override
  String get sharingHealthBodyStoredInput =>
      'На этом телефоне есть обновления этого круга, которые пока не удалось обработать. Пока они не обработаны, Haven не отправляет ваше местоположение в этот круг.';

  @override
  String get sharingHealthBodySessionHeld =>
      'Haven ещё закрывает предыдущее соединение, поэтому обмен местоположением приостановлен. Он возобновится, как только это завершится. Перезагрузка телефона всегда снимает эту паузу.';

  @override
  String get sharingHealthRepairHintAnyMember =>
      'Переподключается к реле, повторяет отправку вашего местоположения и может выдать этому кругу новые ключи шифрования';

  @override
  String get sharingHealthAttentionAnnouncement =>
      'Обмен местоположением в этом круге требует внимания. Откройте «Сведения о круге», чтобы узнать причину.';

  @override
  String changeNoticeArrivedAnnouncement(String circleName) {
    return 'Появилась заметка о недавних изменениях в круге «$circleName», которая требует вашего внимания. Откройте сведения об этом круге, чтобы её прочитать.';
  }

  @override
  String get circleDetailsAttentionTooltip =>
      'Сведения о круге, требуется внимание';

  @override
  String circleRowAttentionSemantics(String circleName) {
    return '$circleName, требуется внимание';
  }

  @override
  String get changeNoticeHeading => 'Изменения в этом круге';

  @override
  String get changeNoteRemovalUndone =>
      'Изменение в этом круге не прошло. Если оно кого-то удаляло, те, кого оно должно было удалить, по-прежнему в круге и могут видеть то, чем в нём делятся.';

  @override
  String get changeNoteChangeUndone =>
      'Изменение в этом круге не прошло, поэтому ничего не изменилось. Если это ваше изменение и оно всё ещё нужно, внесите его снова.';

  @override
  String get changeNoteMayBeOutOfStep =>
      'Изменение в этом круге могло дойти до остальных участников незаметно для этого телефона, поэтому этот телефон может быть с ними не синхронизирован.';

  @override
  String get changeNoteReinviteOwed =>
      'Кто-то из приглашённых вами числится в этом круге, но не может вступить, потому что Haven не может отправить этому человеку приглашение. Удалите этого человека из круга и добавьте снова.';

  @override
  String get changeNoteChangeUnrecorded =>
      'Изменение в этом круге не удалось сохранить, поэтому оно не отправлено.';

  @override
  String get changeNoteQueuedChangeDropped =>
      'Изменение, ожидавшее внесения в этом круге, отменено, потому что его больше нельзя было внести так, как было запрошено. Возможно, оно уже внесено другим способом.';

  @override
  String get changeNoteQueuedChangesHeld =>
      'Некоторые изменения в этом круге всё ещё ждут внесения.';

  @override
  String get changeNoteQueuedRemovalDropped =>
      'Запрошенное вами удаление в этом круге не выполнено. Те, кого вы пытались удалить, возможно, всё ещё в круге.';

  @override
  String get changeNoteChangeWithdrawn =>
      'Изменение другого участника в этом круге заменило одно из ваших, поэтому ваше не было внесено. Внесите его снова, если оно всё ещё нужно.';

  @override
  String get changeNoteWelcomeOwed =>
      'Haven не удалось убедиться, что приглашение в этот круг отправлено. Если человек не вступил в круг, удалите его из круга и добавьте снова, чтобы отправить новое приглашение. Если это не поможет, возможно, этому человеку нужно сменить реле, через которые он получает приглашения.';

  @override
  String get changeNoteWelcomeTooLarge =>
      'Не удалось отправить приглашение в этот круг, потому что оно слишком большое для каждого из реле, через которые приглашённый человек получает приглашения. Если просто добавить этого человека снова, это не поможет. Сначала ему нужно начать получать приглашения через реле, которое принимает сообщения большего размера. После этого вы сможете удалить его из круга и добавить снова.';

  @override
  String get changeNoteCircleFull =>
      'Приглашение в этот круг, ожидавшее отправки, отменено, потому что круг не может принять всех, кого оно должно было добавить. Никто не добавлен.';

  @override
  String get changeNoteUnreadLocation =>
      'Некоторые недавние обновления, отправленные в этот круг, не удалось открыть на этом телефоне.';

  @override
  String get changeNoticeStillInCircleLabel => 'Всё ещё в круге:';

  @override
  String get changeNoticeRemoveAgain => 'Удалить снова';

  @override
  String get changeNoticeReviewMembers => 'Просмотреть участников';

  @override
  String get changeNoticeKeepMembers => 'Оставить в круге';

  @override
  String get changeNoticeKeepConfirmTitle => 'Оставить в круге?';

  @override
  String get changeNoticeKeepConfirmBody =>
      'Haven больше не будет приостанавливать отправку вашего местоположения в этот круг из-за этого удаления. Те, кого вы пытались удалить и кто всё ещё в круге, останутся в нём и будут видеть ваше местоположение всякий раз, когда Haven будет отправлять его в этот круг.';

  @override
  String get changeNoticeKeepConfirmAction => 'Оставить';

  @override
  String circleMemberLastSeenMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Последнее местоположение: $countString минуты назад',
      many: 'Последнее местоположение: $countString минут назад',
      few: 'Последнее местоположение: $countString минуты назад',
      one: 'Последнее местоположение: $countString минуту назад',
    );
    return '$_temp0';
  }

  @override
  String get mapThisLocation => 'это место';

  @override
  String get mapMemberFallbackName => 'участник';

  @override
  String mapOpenInAppleMapsTitle(String label) {
    return 'Открыть $label в Apple Maps?';
  }

  @override
  String get mapOpenInAppleMapsBody =>
      'В Apple Maps передаётся только координата на карте, без имени или личности.';

  @override
  String get mapOpenInAppleMapsConfirm => 'Открыть в Apple Maps';

  @override
  String get mapOpenMapsError => 'Не удалось открыть Maps';

  @override
  String get mapControlsZoomIn => 'Приблизить';

  @override
  String get mapControlsZoomOut => 'Отдалить';

  @override
  String get mapControlsRecenter => 'Центрировать';

  @override
  String get mapControlsRecenterFab => 'Центрировать на моём местоположении';

  @override
  String get mapAttributionCreditsButton => 'Авторы карты и лицензия';

  @override
  String get userLocationMarkerSemantics => 'Маркер вашего местоположения';

  @override
  String userLocationMarkerApproximateSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Ваше примерное местоположение, определено $countString минуты назад',
      many:
          'Ваше примерное местоположение, определено $countString минут назад',
      few:
          'Ваше примерное местоположение, определено $countString минуты назад',
      one:
          'Ваше примерное местоположение, определено $countString минуту назад',
      zero: 'Ваше примерное местоположение, определено меньше минуты назад',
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
      other: '$countString минуты назад',
      many: '$countString минут назад',
      few: '$countString минуты назад',
      one: '$countString минуту назад',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerNamedSemantics(String name) {
    return 'Маркер участника $name';
  }

  @override
  String get memberMarkerGenericSemantics => 'Маркер участника';

  @override
  String memberMarkerLastSeenSemantics(String base, String age) {
    return '$base, последний раз виден $age';
  }

  @override
  String memberMarkerOffScreenSemantics(String name, String direction) {
    return '$name за пределами экрана, направление: $direction; нажмите, чтобы посмотреть';
  }

  @override
  String memberMarkerOffScreenGenericSemantics(String direction) {
    return 'Один из участников за пределами экрана, направление: $direction; нажмите, чтобы посмотреть';
  }

  @override
  String get compassNorth => 'север';

  @override
  String get compassNorthEast => 'северо-восток';

  @override
  String get compassEast => 'восток';

  @override
  String get compassSouthEast => 'юго-восток';

  @override
  String get compassSouth => 'юг';

  @override
  String get compassSouthWest => 'юго-запад';

  @override
  String get compassWest => 'запад';

  @override
  String get compassNorthWest => 'северо-запад';

  @override
  String get commonAdd => 'Добавить';

  @override
  String get addRelaySheetTitleInbox => 'Добавить входящее реле';

  @override
  String get addRelaySheetTitleKeyPackage => 'Добавить реле KeyPackage';

  @override
  String get addRelaySheetTitleProfile => 'Добавить реле профиля';

  @override
  String get addRelaySheetHint => 'wss://relay.example.com';

  @override
  String get addRelaySheetPasteTooltip => 'Вставить из буфера обмена';

  @override
  String get addRelaySheetErrorEmpty => 'Введите адрес реле.';

  @override
  String get addRelaySheetErrorInsecureScheme =>
      'Используйте wss://, чтобы трафик к этому реле был зашифрован.';

  @override
  String get addRelaySheetErrorHasCredentials =>
      'URL реле не должен содержать учётных данных.';

  @override
  String get addRelaySheetErrorInvalidFormat =>
      'Введите адрес реле в виде wss://relay.example.com.';

  @override
  String get avatarSemanticsLabel => 'Аватар пользователя';

  @override
  String avatarSemanticsFor(String initials) {
    return 'для $initials';
  }

  @override
  String get avatarSemanticsOnline => 'в сети';

  @override
  String get avatarSemanticsOffline => 'не в сети';
}
