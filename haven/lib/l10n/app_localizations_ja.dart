// ignore: unused_import
import 'package:intl/intl.dart' as intl;
import 'app_localizations.dart';

// ignore_for_file: type=lint

/// The translations for Japanese (`ja`).
class AppLocalizationsJa extends AppLocalizations {
  AppLocalizationsJa([String locale = 'ja']) : super(locale);

  @override
  String get appearanceTitle => '外観';

  @override
  String get appearanceThemeHeader => 'テーマ';

  @override
  String get appearanceThemeSystem => 'システムの設定に合わせる';

  @override
  String get appearanceThemeSystemSubtitle => 'デバイスの設定に従います';

  @override
  String get appearanceThemeLight => 'ライト';

  @override
  String get appearanceThemeLightSubtitle => '常にライトテーマを使用します';

  @override
  String get appearanceThemeDark => 'ダーク';

  @override
  String get appearanceThemeDarkSubtitle => '常にダークテーマを使用します';

  @override
  String get appearanceLanguageTitle => '言語';

  @override
  String get languageSystemDefault => 'システムの設定に合わせる';

  @override
  String get commonTryAgain => '再試行';

  @override
  String get commonDismiss => '閉じる';

  @override
  String get commonSettings => '設定';

  @override
  String get commonInvitations => '招待';

  @override
  String commonPendingInvitations(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '保留中の招待$countString件',
    );
    return '$_temp0';
  }

  @override
  String get commonBack => '戻る';

  @override
  String get commonContinue => '続ける';

  @override
  String get commonSkip => 'スキップ';

  @override
  String get commonRetry => '再試行';

  @override
  String onboardingStepOf(int current, int total) {
    final intl.NumberFormat currentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String currentString = currentNumberFormat.format(current);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'ステップ $currentString / $totalString';
  }

  @override
  String get onboardingAppName => 'Haven';

  @override
  String get onboardingWelcomeHeadline => 'プライベートで、検閲に強い位置情報共有。';

  @override
  String get onboardingWelcomeCta => 'はじめる';

  @override
  String get onboardingValueProp1Title => 'あなたを見られるのはサークルのメンバーだけ';

  @override
  String get onboardingValueProp2Title => '誰にも止められない';

  @override
  String get onboardingValueProp3Title => 'アカウントは不要';

  @override
  String get onboardingValueProp1Summary =>
      '端末上で暗号化。あなたが選んだサークルだけが読めます。データを運ぶリレーにも読めません。';

  @override
  String get onboardingValueProp2Summary =>
      '中央サーバーなし。独立したリレーで動作します。多くの人が運営しているので、一つの会社が止めることはできません。';

  @override
  String get onboardingValueProp3Summary =>
      'メール、電話番号、登録は不要。秘密鍵が端末から出ることはありません。Haven が選ぶ匿名の名前をそのまま使っても、好きな名前に変えても構いません。';

  @override
  String get onboardingCreateIdentityTitle => '識別情報を作成';

  @override
  String get onboardingCreateIdentityCta => '識別情報を作成';

  @override
  String get onboardingCreateIdentityLoading => '準備しています…';

  @override
  String get onboardingFinishingSetup => '設定を完了しています…';

  @override
  String get onboardingFinishSetupError =>
      'アカウントの設定を完了できませんでした。接続を確認して、もう一度お試しください。';

  @override
  String get onboardingFinishSetupClockError =>
      'リレーがこの端末の時刻を受け付けないため、アカウントの設定を完了できませんでした。端末の設定で日付と時刻の自動設定をオンにしてから、もう一度お試しください。';

  @override
  String get onboardingCreateIdentityImportPrompt => 'すでに鍵をお持ちですか？';

  @override
  String get onboardingCreateIdentityImportLink => '代わりにインポートする';

  @override
  String get onboardingCreateIdentityError => '識別情報の作成中に問題が発生しました。もう一度お試しください。';

  @override
  String get onboardingImportTitle => '既存の鍵をインポート';

  @override
  String get onboardingImportBody => 'ほかの Haven 対応アプリでバックアップした秘密鍵を貼り付けてください。';

  @override
  String get onboardingImportHint => 'nsec1…';

  @override
  String get onboardingImportCta => 'インポート';

  @override
  String get onboardingImportLoading => 'インポートしています…';

  @override
  String get onboardingImportInvalid => '有効な秘密鍵ではないようです。ご確認のうえ、もう一度お試しください。';

  @override
  String get onboardingImportError => 'その鍵をインポートできませんでした。ご確認のうえ、もう一度お試しください。';

  @override
  String get onboardingDisplayNameHint => '例: アレックス';

  @override
  String get onboardingDisplayNameError => 'その名前を保存できませんでした。もう一度お試しください。';

  @override
  String get onboardingPhotoNotSaved => '写真を保存できませんでした。あとで「設定」の「識別情報」から追加できます。';

  @override
  String get onboardingAddPhotoOptional => '写真を追加（任意）';

  @override
  String get commonCancel => 'キャンセル';

  @override
  String get commonOpenSettings => '設定を開く';

  @override
  String get settingsTitle => '設定';

  @override
  String get settingsIdentityTitle => '識別情報';

  @override
  String get settingsRelaysTitle => 'リレー';

  @override
  String get settingsLocationTitle => '位置情報';

  @override
  String get settingsLocationSubtitleOn => 'バックグラウンド共有はオンです';

  @override
  String get settingsLocationSubtitleOff => 'Haven を開いている間だけ';

  @override
  String get settingsMapStyleTitle => '地図のスタイル';

  @override
  String get settingsAboutTitle => 'このアプリについて';

  @override
  String get diagnosticReportTitle => '診断レポート';

  @override
  String get diagnosticReportIntro =>
      'この端末での共有、招待、リレーの動作状況を短くまとめたもので、不具合を報告するときに添えることができます。Haven の開発チームが読めるよう、レポート自体は英語で書かれています。';

  @override
  String get diagnosticReportPrivacy =>
      'このレポートには、名前、位置情報、鍵、リレーのアドレスは含まれません。Haven がこのレポートをどこかに送信することは決してありません。誰に見せるかは、あなたが決めます。';

  @override
  String get diagnosticReportBuilding => 'レポートを準備しています';

  @override
  String get diagnosticReportCopy => 'レポートをコピー';

  @override
  String get diagnosticReportCopied => 'レポートをコピーしました';

  @override
  String get settingsDebugOverlayTitle => 'デバッグログのオーバーレイ';

  @override
  String get settingsDebugOverlaySubtitle => 'ログ出力を画面に表示します';

  @override
  String get relaySettingsTitle => 'リレー';

  @override
  String get relaySettingsNoIdentityTitle => '識別情報がありません';

  @override
  String get relaySettingsNoIdentityMessage => 'リレーを管理するには、まず識別情報を作成してください。';

  @override
  String get relaySettingsLoadIdentityError => '識別情報を読み込めませんでした。';

  @override
  String get relaySettingsInboxTitle => '受信トレイのリレー';

  @override
  String get relaySettingsKeyPackageTitle => 'KeyPackage リレー';

  @override
  String get relaySettingsProfileTitle => 'プロフィールリレー';

  @override
  String get relaySettingsProfileUnderflowTitle => 'プロフィールの取得を一時停止中';

  @override
  String get relaySettingsProfileUnderflowMessage =>
      'プロフィールリレーが少なくなりすぎたため、メンバーの名前と写真が更新されなくなります。';

  @override
  String get relaySettingsProfileUnderflowRestoreButton => 'デフォルトのプロフィールリレーを復元';

  @override
  String get relaySettingsLoadRelaysError => 'リレーを読み込めませんでした。';

  @override
  String get relaySettingsAddRelay => 'リレーを追加';

  @override
  String get relaySettingsRestoreDefaults => 'デフォルトに戻す';

  @override
  String get relaySettingsAddRelayError => 'リレーを追加できませんでした。';

  @override
  String get relaySettingsRemoveRelayError => 'リレーを削除できませんでした。';

  @override
  String get relaySettingsRestoreTitle => 'デフォルトのリレーに戻しますか？';

  @override
  String relaySettingsRestoreBody(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '現在の$countString件のリレーが Haven のデフォルトに置き換えられます。この操作は元に戻せません。',
    );
    return '$_temp0';
  }

  @override
  String get relaySettingsRestoreConfirm => '戻す';

  @override
  String get relaySettingsRestoreSuccess => 'デフォルトに戻しました。';

  @override
  String get relaySettingsRestoreError => 'デフォルトに戻せませんでした。';

  @override
  String relaySettingsRemoveTooltip(String url) {
    return '$url を削除';
  }

  @override
  String get relaySettingsStatusChecking => '確認中';

  @override
  String relaySettingsKindLine(String kind, String status) {
    return '$kind: $status';
  }

  @override
  String get relaySettingsKindKeyPackage => 'KeyPackage';

  @override
  String get relaySettingsKindRelayList => 'リレーのリスト';

  @override
  String get relaySettingsKindInboxList => '受信トレイのリスト';

  @override
  String get relaySettingsPresencePublished => '公開済み';

  @override
  String get relaySettingsPresenceMissing => 'なし';

  @override
  String get relaySettingsPresenceOutdated => '古いバージョン';

  @override
  String get relaySettingsLookupTitle => '検索用リレー';

  @override
  String get relaySettingsPublishingHeld =>
      'リレー設定に関するお知らせを確認して先に進むまで、Haven はリレーの設定も招待用の鍵も公開しません';

  @override
  String get relaySettingsStatusNotChecked => '未確認';

  @override
  String get relaySettingsPresencePublishing => '公開中…';

  @override
  String get relaySettingsPresenceRefused => 'リレーが保存を拒否しました';

  @override
  String get relaySettingsPresenceUnconfirmed => 'リレーが保存を確認しませんでした';

  @override
  String get relaySettingsPresenceNoAnswer => '確認できませんでした';

  @override
  String get relaySettingsPresenceHeld => '保留中';

  @override
  String relaySettingsInfoTooltip(String section) {
    return '$sectionについて';
  }

  @override
  String get relaySettingsInboxInfoWhat =>
      '誰かがあなたをサークルに招待すると、その招待はこれらのリレーに届けられます。リレーとは、メッセージを中継する独立したサーバーです。Haven は、新しい招待が届いていないか、これらのリレーを確認します。';

  @override
  String get relaySettingsInboxInfoKeeps =>
      'Haven は、ここにあなたの受信トレイのリストを保管します。これは、どのリレーがあなたの受信トレイなのかを示す短い公開メモで、ほかの人が招待の送り先を知るためのものです。そのコピーは、このページの下にある検索用リレーにも送られます。招待は、あなただけが開けられるように封がされています。';

  @override
  String get relaySettingsInboxInfoMissing =>
      'Haven を使う人は検索用リレーであなたの受信トレイのリストを探し、ほかのアプリはあなた自身のリレーで探すことがあるため、Haven は両方にコピーを置いています。各行には、そのリレーに最新のバージョンがあるかどうかが表示されます。';

  @override
  String get relaySettingsInboxInfoActions =>
      '信頼できるリレーを追加したり、不要になったリレーを削除したりできます。Haven では、このリストの最後のリレーは削除できません。このリストのリレーはすべて公開されており、あなたの受信トレイのリストで誰でも見ることができます。リレーを削除すると、Haven はそのリレーに、あなたの古いリストを削除するよう依頼します。';

  @override
  String get relaySettingsInboxInfoTechnical =>
      '技術に興味のある方へ: あなたの受信トレイのリストは kind 10050 の Nostr イベントで、招待は kind 1059 のギフトラップされたイベントとして届きます。';

  @override
  String get relaySettingsKeyPackageInfoWhat =>
      'あなたをサークルに追加するには、招待する人があなたの招待用の鍵を必要とします。この鍵は KeyPackage と呼ばれます。Haven はこれをこれらのリレーに置いておくので、あなたの端末の電源が切れているときでも、ほかの人はあなたを招待できます。';

  @override
  String get relaySettingsKeyPackageInfoKeeps =>
      'Haven は、ここに二つのものを保管します。あなたの KeyPackage と、あなたのリレーのリストです。リレーのリストは、どのリレーがあなたの KeyPackage を保管しているかを示す短い公開メモです。リレーのリストのコピーは、検索用リレーにも送られます。あなたの KeyPackage は、このリストのリレーにだけ送られます。KeyPackage が使われると、Haven は新しいものに置き換えます。また、ときどき更新もします。';

  @override
  String get relaySettingsKeyPackageInfoMissing =>
      '各行には、そのリレーに最新の KeyPackage とリレーのリストがあるかどうかが表示されます。リレーにあなたの KeyPackage がない場合や、Haven がすでに置き換えた古いものしかない場合、そこで KeyPackage を探す人は、あなたを招待できないことがあります。';

  @override
  String get relaySettingsKeyPackageInfoActions =>
      'リレーを追加したり削除したりできます。Haven では、このリストの最後のリレーは削除できません。このリストのリレーはすべて公開されており、あなたのリレーのリストで誰でも見ることができます。リレーを削除すると、Haven はそのリレーに、あなたの古いリレーのリストを削除するよう依頼します。';

  @override
  String get relaySettingsKeyPackageInfoTechnical =>
      '技術に興味のある方へ: KeyPackage は kind 30443 の Marmot イベントで、リレーのリストは kind 10002 の NIP-65 イベントです。';

  @override
  String get relaySettingsProfileInfoWhat =>
      '名前や写真を保存すると、Haven はあなたの公開プロフィールをこれらのリレーに送信します。Haven は、ほかのメンバーの名前と写真もここで調べます。';

  @override
  String get relaySettingsProfileInfoKeeps =>
      'これらのリレーでは、誰でもあなたのプロフィールを調べることができます。写真そのものは別の写真用サーバーに保存されていて、プロフィールにはその写真のウェブアドレスが含まれています。';

  @override
  String get relaySettingsProfileInfoPrivacy =>
      'Haven は、あなたのプロフィールをこれらのリレーにだけ送信し、これらのリレーを、あなたの招待を中継するリレーとは分けています。プロフィールは公開されているため、ほかのアプリがそれを別の場所にコピーすることがあります。Haven はこのリストをあなたの端末に保存し、決して公開しません。ここにあるリレーのうち、Haven でのあなたのほかの通信も中継するものには、警告が表示されます。';

  @override
  String get relaySettingsProfileInfoActions =>
      'リレーを追加できます。Haven に組み込まれたプロフィールリレーは、Haven が必ず追加し直すため、削除できません。このセクションでは、リレーごとの記号は表示されません。保存したプロフィールは「識別情報」ページに表示されます。';

  @override
  String get relaySettingsProfileInfoTechnical =>
      '技術に興味のある方へ: あなたのプロフィールは kind 0 の Nostr イベントで、写真は Blossom サーバーに保存されています。';

  @override
  String get relaySettingsLookupInfoWhat =>
      '検索用リレーは、よく知られた公開リレーです。ある人の識別情報しかわからないとき、アプリはここでその人のリレーを探します。これらのリレーは Haven が選んだもので、Haven を使うすべての人に共通です。Haven は、あなたが招待する人を見つけるためにも、これらのリレーを使います。';

  @override
  String get relaySettingsLookupInfoKeeps =>
      'あなたの識別情報しか知らない人でもあなたを招待できるよう、Haven はあなたの受信トレイのリストとリレーのリストを、手を加えずにそのままここにコピーします。それらのリストに非公開のリレーが含まれている場合、その名前もここで見える状態になります。検索用リレーとしての役割で Haven がここにコピーするのは、この二つのリストだけです。一部の検索用リレーは、Haven のデフォルトの受信トレイのリレーや KeyPackage リレーでもあります。それらがあなたのリストに含まれている間は、それぞれのセクションで説明しているものも保管します。';

  @override
  String get relaySettingsLookupInfoMissing =>
      '各行には、そのリレーに両方のリストの最新バージョンがあるかどうかが表示されます。検索用リレーにそれらのリストがない場合や、古いバージョンしかない場合、そこで探す人はあなたを見つけられないことがあります。同じリレーが複数のセクションに表示されることがありますが、各セクションには、その役割に必要なものだけが表示されます。';

  @override
  String get relaySettingsLookupInfoActions =>
      'このリストは Haven に組み込まれているため、ここで変更することはできません。あなたが管理できるのは、上にある「受信トレイのリレー」と「KeyPackage リレー」のリストです。';

  @override
  String get relaySettingsLookupInfoTechnical =>
      '技術に興味のある方へ: Haven は、あなたの kind 10050 と kind 10002 のイベントをこれらのリレーにコピーします。kind 30443 は、あなたの KeyPackage リレーにだけ送られます。';

  @override
  String get relaySettingsLegendTitle => '記号の意味';

  @override
  String get relaySettingsLegendCurrent => '公開済み: このリレーには最新のバージョンがあります。';

  @override
  String get relaySettingsLegendPublishing =>
      '公開中: Haven は送信済みで、リレーが保存を確認するのを待っています。';

  @override
  String get relaySettingsLegendChecking =>
      '確認中、または未確認: Haven がリレーに何があるかを問い合わせているところか、まだ問い合わせていないかのどちらかです。';

  @override
  String get relaySettingsLegendNotOnRelay =>
      'このリレーにはまだありません: リレーにない、古いバージョンである、リレーが保存を拒否した、リレーが保存を確認しなかった、のいずれかです。どれに当たるかは、記号をタップすると表示されます。Haven は、起動するたびに確認します。Haven を開いている間は、さらに、KeyPackage を約10分ごとに、リストを約30分ごとに確認します。リレーにまだ最新のバージョンがなければ、Haven はもう一度送信します。リレーが KeyPackage の保存を拒否した場合や、保存を確認しなかった場合、Haven はもう一度送信するまで、通常より長く間を空けることがあります。Haven に共有の自動再開が許可されている場合は、バックグラウンドでも KeyPackage を送信できます。あなたのリレーのどれかにこの表示が続く場合は、そのリレーを別のリレーに置き換えることができます。';

  @override
  String get relaySettingsLegendKeyPackageClock =>
      'あなたの KeyPackage が作成されたときに、この端末の時刻が実際より進んでいた場合、KeyPackage が公開済みと表示されていても、はじめのうちは、ほかの人があなたを招待できないことがあります。そのときは、KeyPackage の作成時にこの端末が示していた時刻に、実際の時刻が追いつくまで、待つ必要があるかもしれません。';

  @override
  String get relaySettingsLegendNoAnswer =>
      '確認できませんでした: リレーが応答しませんでした。あなたの端末がオフラインになっているか、リレーが停止しているのかもしれません。Haven は次の確認のときに、もう一度問い合わせます。';

  @override
  String get relaySettingsLegendHeld =>
      '保留中: Haven はいま、これを公開していません。理由は、このページにあるお知らせで説明しています。';

  @override
  String get relaySettingsHeldNoRelays =>
      '上のリストのうち、リレーが一つもないものは、Haven には公開先がありません。もう一度公開するには、空のリストごとに「デフォルトに戻す」を使ってください。';

  @override
  String get relaySettingsHeldNotYetPublished =>
      'Haven は、あなたのリレーに関するリストの一つを、まだ公開していません。次の確認のときに公開します。';

  @override
  String relaySettingsCheckSettled(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'リレーの確認が完了しました。$count件のリレーは、最新の状態であることを確認できていません。',
      one: 'リレーの確認が完了しました。$count件のリレーは、最新の状態であることを確認できていません。',
      zero: 'リレーの確認が完了しました。すべて最新の状態です。',
    );
    return '$_temp0';
  }

  @override
  String relaySettingsAddedRelayUpToDate(String relay) {
    return '$relay は最新の状態です。';
  }

  @override
  String relaySettingsAddedRelayNotUpToDate(String relay) {
    return '$relay は、最新の状態であることを確認できていません。理由は、そのリレーの行に表示されています。';
  }

  @override
  String get relaySettingsEmptyTitle => 'リレーが設定されていません';

  @override
  String get relaySettingsEmptyMessage =>
      'ほかの人があなたに連絡できるよう、リレーが少なくとも1件必要です。下をタップして Haven のデフォルトに戻してください。';

  @override
  String get relaySettingsProfileContaminationTooltip => 'Haven のほかの通信も中継します';

  @override
  String relaySettingsProfileContaminationSemantics(String url) {
    return '警告: $url は Haven でのあなたのほかの通信も中継しているため、このリレーがあなたのプロフィールとその通信を結び付ける可能性があります';
  }

  @override
  String get relaySettingsInboxRefused =>
      'このリレーは、あなた宛ての招待の読み取りを Haven に許可しませんでした。このリレーを削除するか、別のリレーを追加してください。';

  @override
  String get relaySettingsInboxRefusedTooltip => '招待の読み取りを許可しませんでした';

  @override
  String relaySettingsInboxRefusedSemantics(String url) {
    return '警告: $url は、あなた宛ての招待の読み取りを Haven に許可しませんでした';
  }

  @override
  String get relaySettingsInboxAllRefusedTitle =>
      '受信トレイのリレーはどれも、あなた宛ての招待の読み取りを Haven に許可しませんでした';

  @override
  String get relaySettingsInboxAllRefusedMessage =>
      '受信トレイのリレーのいずれかが招待の読み取りを Haven に許可するまで、あなた宛ての招待は届きません。デフォルトに戻すか、別のリレーを追加してください。';

  @override
  String get locationSettingsTitle => '位置情報';

  @override
  String get locationSettingsDisabledSnack => 'バックグラウンド共有をオフにしました';

  @override
  String get locationSettingsEnabledSnack => 'バックグラウンド共有をオンにしました';

  @override
  String get locationSettingsNotificationDeniedSnack =>
      'バックグラウンド共有を Android が継続するには通知が必要です。今はオフのままです。オンにするには Haven の通知を許可してください。';

  @override
  String get locationSettingsBatteryOptSnack =>
      'オンになりました。一部の端末では、バッテリー最適化により共有が一時停止することがあります。確実に動かすには、Haven をバッテリー最適化の対象から除外してください。';

  @override
  String get locationSettingsBatteryOptNote =>
      'Haven はまだバッテリー最適化の対象になっています。一部の端末では、これによりバックグラウンド共有が予告なく停止されることがあります。共有を確実に続けるには、Haven を対象から除外してください。';

  @override
  String get locationSettingsAndroidBackgroundRestrictedNote =>
      'Android がバックグラウンドでの Haven のバッテリー使用を制限しているため、共有が停止し、自動的には再開されないことがあります。この設定は Haven のアプリ設定の「バッテリー」で変更できます。';

  @override
  String get locationSettingsIosBackgroundRefreshNote =>
      'Haven の「Appのバックグラウンド更新」がオフになっているため、Haven が閉じられたあと、iOS がバックグラウンドで Haven を再び起動しないことがあります。';

  @override
  String get locationSettingsIosLowPowerNote =>
      '低電力モードがオンになっています。低電力モード中は「Appのバックグラウンド更新」が一時停止されるため、低電力モードがオフになるまで、iOS がバックグラウンドで Haven を再び起動しないことがあります。';

  @override
  String get locationSettingsErrorSnack => '問題が発生しました';

  @override
  String get locationSettingsIntro =>
      'Haven は、アプリを開いている間、あなたの位置情報をサークルと共有します。これをオンにすると、Haven がバックグラウンドにある間もサークルのメンバーは位置情報を見続けられます。Haven をスワイプして消しても、この設定はオフになりません。オフにできるのは下のスイッチだけです。';

  @override
  String get locationSettingsIntroAndroid =>
      'Haven をスワイプして最近使ったアプリの一覧から消しても、共有は続きます。端末が正常に再起動したあとや Haven がアップデートされたあと、Haven に位置情報の利用を常に許可している場合（Android 10 以前では、位置情報の利用を許可している場合）は、共有が自動的に再開されます。許可していない場合や、端末の電源が突然切れたり端末がクラッシュしたりした場合は、共有は停止したままになり、Haven が通知を表示します。その通知をタップすると共有を再開できます。Haven がこの通知を表示するのは理由ごとに一度だけで、毎回表示するわけではありません。Android の「停止」または「強制停止」で Haven を止めた場合は、Haven を開くまで共有は停止したままです。';

  @override
  String get locationSettingsIntroAndroidNoUpdateResume =>
      'Haven をスワイプして最近使ったアプリの一覧から消しても、共有は続きます。端末が正常に再起動したあと、Haven に位置情報の利用を常に許可している場合は、共有が自動的に再開されます。許可していない場合や、Haven がアップデートされた場合、端末の電源が突然切れたり端末がクラッシュしたりした場合は、共有は停止したままになり、Haven が通知を表示します。その通知をタップすると共有を再開できます。Haven がこの通知を表示するのは理由ごとに一度だけで、毎回表示するわけではありません。Android の「停止」または「強制停止」で Haven を止めた場合は、Haven を開くまで共有は停止したままです。';

  @override
  String get locationSettingsIntroIos =>
      '位置情報を「常に」に設定している場合、Haven が閉じられたあとも、移動していなくても、iOS が決めたタイミングで共有が自動的に再開されることがあります。ただし、必ず再開されるとは限りません。iOS は、数百メートル移動したあとのほか、バックグラウンドでアプリを更新するときにも、Haven を起動することがあります。Haven をスワイプして閉じた場合でも、共有が自動的に再開されることはありますが、通常 iOS は数百メートル移動するまで待ちます。端末の再起動後は、さらにロックを解除してからでないと再開されません。「このAppの使用中のみ許可」の場合は、Haven が閉じられると共有は停止し、Haven を開くと再開されます。';

  @override
  String get locationSettingsToggleTitle => 'バックグラウンドで共有';

  @override
  String get locationSettingsToggleSubtitle => 'Haven がバックグラウンドにある間も共有を続けます';

  @override
  String get locationSettingsIosLimitedNote =>
      '現在の権限のままでも、バックグラウンドでの共有は続き、その間 iOS は画面上部に青い位置情報バーを表示します。Haven が閉じられると、もう一度開くまで共有は停止します。設定で Haven の位置情報を「常に」にすると、Haven が閉じられたあとも、移動していなくても、iOS が決めたタイミングで共有が自動的に再開されることがあります。「常に」の場合、iOS はこの位置情報バーの代わりに、ステータスバーに位置情報の矢印を表示することがあります。';

  @override
  String get locationSettingsResumeConsentNote =>
      'バックグラウンド共有はオンになっています。端末の再起動などで共有が停止した場合、更新されたバックグラウンド共有のお知らせに同意するまで、Haven が自動的に共有を再開することはありません。';

  @override
  String get locationSettingsResumeConsentAction => 'お知らせを確認';

  @override
  String locationSettingsAndroidAllTimeNote(String optionLabel) {
    return 'Haven の位置情報の権限が「$optionLabel」になっていないため、端末の再起動や Haven のアップデートのあと、共有は自動的には再開されません。その場合、Haven を開くまで共有は停止したままです。Haven が通知で知らせるのは最初の一度だけです。';
  }

  @override
  String get locationSettingsAndroidAllTimeAction => '権限を変更';

  @override
  String get locationBackgroundAllTimeOptionFallback => '常に許可';

  @override
  String get locationSettingsAndroidHeader => '確実に動かすためのOS設定';

  @override
  String get locationSettingsAndroidNotification =>
      'Android がバックグラウンドサービスを維持できるよう、Haven には常駐の通知が必要です。通知の権限を拒否した場合は、設定を開いて Haven の通知を許可してください。';

  @override
  String get locationSettingsAndroidBattery =>
      'バックグラウンド共有を確実にするため、Haven をバッテリー最適化の対象からも除外してください。設定 → アプリ → Haven → バッテリー → 制限なし と進みます。';

  @override
  String get locationSettingsAndroidVendors =>
      'Samsung 端末では、Haven を「スリープ状態のアプリ」から外してください（デバイスケア → バッテリー → バックグラウンドでの使用制限）。Xiaomi 端末では、Haven の自動起動を有効にしてください。';

  @override
  String get locationSettingsIosGuidance =>
      'バックグラウンド共有がオンの間、Haven は位置情報のセッションを維持し、サークルのメンバーがあなたを見失わないようにします。';

  @override
  String get locationSettingsIosIndicatorArrow =>
      'iOS は、Haven が位置情報を使用している間、ステータスバーに位置情報の矢印を表示します。その後もしばらくの間、「位置情報サービス」の設定で Haven の隣に同じ矢印が表示されたままになります。';

  @override
  String get locationSettingsIosIndicatorBar =>
      '位置情報の権限が「常に」になっている場合、Haven が位置情報を使用している間、iOS は画面上部に青い位置情報バーを表示します。';

  @override
  String get locationDisclosureTitle => '位置情報の共有について';

  @override
  String get locationDisclosureWhy =>
      'Haven は、あなたが選んだサークルのメンバーに、あなたの現在地をリアルタイムで表示します。メンバーの現在地も、地図上であなたに表示します。そのため Haven には、端末の正確な位置情報を使用する権限が必要です。';

  @override
  String get locationDisclosureHow =>
      'あなたの位置情報は端末上でエンドツーエンドで暗号化されます。そのため、読めるのはあなたが選んだサークルのメンバーだけで、Haven には読めません。Haven には自前のサーバーがありません。暗号化されたあなたの更新は、ほかの人たちが運営する独立したリレーを経由します。リレーはあなたのネットワークアドレスを見ることはできますが、あなたがどこにいるかを知ることはありません。地図を描くために、Haven は Stadia Maps にあなたとサークルの周辺の地域を要求します。そのため Stadia Maps はその場所をおおまかに知ることになりますが、あなたの名前も、あなたの鍵も、サークルのメンバーが誰かも知ることはありません。Stadia Maps は、個人情報を販売も交換もしないこと、端末にクッキーを保存しないこと、サーバーのログを約2週間保持することを表明しています。これは Stadia Maps 自身の方針であり、Haven がその順守を強制することはできません。';

  @override
  String get locationDisclosureSharing =>
      'Haven を開いていて、あなたがサークルに参加している間、あなたの位置情報は数分おきに自動で送信されます。一時停止する方法はありません。あるサークルとの共有をやめるには、そのサークルを退出してください。';

  @override
  String get locationDisclosureBackgroundAndroid =>
      'このアプリは、アプリが閉じているときや使用していないときでも、サークルとの共有を可能にするために位置情報データを使用します。';

  @override
  String get locationDisclosureBackgroundIos =>
      'このアプリは、Haven がバックグラウンドにあって使用していないときでも、サークルとの共有を可能にするために位置情報データを使用します。位置情報が「常に」に設定されていれば、Haven が閉じられても、移動していなくても、iOS が決めたタイミングで Haven が自動的に共有を再開することがあります。ただし、必ず再開されるとは限りません。iOS は、数百メートル移動したあとのほか、バックグラウンドでアプリを更新するときにも、Haven を起動することがあります。Haven をスワイプして閉じた場合でも、共有が自動的に再開されることはありますが、通常 iOS は数百メートル移動するまで待ちます。端末の再起動後は、さらにロックを解除してからでないと再開されません。「このAppの使用中のみ許可」の場合は、Haven が閉じられると共有は停止し、もう一度開くまで停止したままです。';

  @override
  String get locationDisclosureManage => 'バックグラウンド共有は、設定 → 位置情報 からいつでもオフにできます。';

  @override
  String get locationDisclosureAgree => '同意する';

  @override
  String get locationDisclosureNotNow => '今はしない';

  @override
  String get locationDisclosureUpdateLead =>
      'バックグラウンド共有をオンにしたあとで、その動作が変更されました。Haven は今後、端末の再起動後など、共有が停止したあとでも、以下に説明する場合には自動的に共有を再開できます。「今はしない」を選んでも、バックグラウンド共有はこれまでどおり動作します。ただし、いったん停止すると、Haven を開くまで停止したままになります。';

  @override
  String locationBackgroundAllTimeStep(String optionLabel) {
    return '次に、Android が開く画面で、Haven の位置情報の権限を「$optionLabel」に設定してください。そうすると、端末の再起動後に、また Android 14 以降では Haven のアップデート後にも、共有を自動的に再開できるようになります。設定しない場合、共有は端末の再起動や Haven のアップデートまでは続きますが、その後は Haven を開くまで停止したままになります。';
  }

  @override
  String get fgsNotificationSharing => 'Haven が位置情報とサークルの更新を送受信しています';

  @override
  String get androidResumeNoticeTitle => '位置情報の共有が停止しました';

  @override
  String get androidResumeNoticeBody =>
      'タップして Haven を開き、サークルとの位置情報の共有を再開してください。';

  @override
  String get androidResumeNoticeChannelName => '共有のリマインダー';

  @override
  String get fgsNotificationPaused => 'Haven は一時停止中です。アプリを開くと共有を再開します';

  @override
  String get fgsNotificationOpen => 'Haven は画面に表示されています';

  @override
  String get fgsChannelName => '位置情報の共有';

  @override
  String get fgsChannelDescription =>
      'Haven がバックグラウンドにある間も、暗号化された位置情報の共有を続けます。';

  @override
  String get mapStyleTitle => '地図のスタイル';

  @override
  String get mapStyleMinimalTitle => 'ミニマル';

  @override
  String get mapStyleMinimalSubtitle => 'ライト／ダークのテーマに合わせた、落ち着いたシンプルな地図';

  @override
  String get mapStyleDetailedTitle => '詳細';

  @override
  String get mapStyleDetailedSubtitle => 'フルカラーの道路、ラベル、場所を表示します';

  @override
  String get mapStyleOutdoorsTitle => 'アウトドア';

  @override
  String get mapStyleOutdoorsSubtitle => '陰影のある地形に登山道や公園を表示します';

  @override
  String get mapStylePreviewHeader => 'プレビュー';

  @override
  String get mapStylePreviewCity => '都市';

  @override
  String get mapStylePreviewNature => '自然';

  @override
  String mapStylePreviewSemantics(String scene, String style) {
    return '地図のプレビュー（$scene）: $style';
  }

  @override
  String get aboutTitle => 'このアプリについて';

  @override
  String get aboutHeroName => 'Haven';

  @override
  String get aboutHeroTagline => 'プライベートで、検閲に強い位置情報共有。';

  @override
  String get aboutLicensesTitle => 'オープンソースライセンス';

  @override
  String get aboutLicensesLegalese => '© 2026 Haven · MIT License';

  @override
  String get aboutReportMapIssue => '地図の問題を報告';

  @override
  String get aboutSupportOsm => 'OpenStreetMap を支援する';

  @override
  String get aboutMapAttribution =>
      '© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\n地図データは ODbL に基づいて提供されています';

  @override
  String get aboutLinkOpenError => 'リンクを開けませんでした';

  @override
  String get aboutFooterLicense => 'MIT License のもとで提供されています';

  @override
  String aboutFooterVersion(String version) {
    return 'バージョン $version';
  }

  @override
  String get relaySettingsBackendCaption =>
      'Haven には自前のサーバーがありません。暗号化されたあなたの更新は、「リレー」と呼ばれる独立したサーバーを経由します。リレーが、あなたの位置情報やメッセージを読むことはできません。';

  @override
  String get commonClearAll => 'すべてクリア';

  @override
  String commonMemberCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString人のメンバー',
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
  String get circlesTitle => 'サークル';

  @override
  String get circlesRefreshTooltip => 'サークルを更新';

  @override
  String get circlesRequiresIdentity => 'サークルを作成するには、まず識別情報の設定が必要です';

  @override
  String get circlesCreateCta => 'サークルを作成';

  @override
  String get circlesYourCircles => 'あなたのサークル';

  @override
  String get circlesEmptyTitle => 'まだサークルがありません';

  @override
  String get circlesEmptyMessage => 'サークルを作成して、信頼できる友人や家族と位置情報の共有を始めましょう。';

  @override
  String get circlesSheetEmptyMessage => 'サークルを作成して、信頼できる相手と位置情報の共有を始めましょう。';

  @override
  String get circlesLoadError => 'サークルを読み込めませんでした';

  @override
  String get circlesSelectToView => 'メンバーを表示するサークルを選択してください';

  @override
  String get circlesNoMembers => 'このサークルにはメンバーがいません';

  @override
  String get createCircleTitle => 'メンバーを追加';

  @override
  String createCircleSelectedCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '選択中（$countString）';
  }

  @override
  String get createCircleEmptyTitle => 'サークルのメンバーを追加';

  @override
  String get createCircleEmptyMessage => '公開鍵で検索するか、QRコードをスキャンしてメンバーを追加します。';

  @override
  String get createCircleNoValidMembers => '招待できる有効なメンバーがいません';

  @override
  String get createCircleNoIdInQr => 'QRコードに有効な公開鍵が見つかりませんでした';

  @override
  String get memberLookupNotFound =>
      'この公開鍵の Haven アカウントは、まだ見つかりません。相手が Haven を設定したばかりの場合は、少し待ってから、もう一度お試しください。';

  @override
  String get memberLookupIncomplete =>
      'この公開鍵を最後まで確認できませんでした。接続を確認して、もう一度お試しください。';

  @override
  String get createCircleSomethingWentWrong => '問題が発生しました';

  @override
  String get nameCircleTitle => 'サークルに名前を付ける';

  @override
  String nameCircleMembersToInvite(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString人のメンバーを招待します',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleNameLabel => 'サークル名';

  @override
  String get nameCircleNameHint => '例: 家族、親しい友人';

  @override
  String get nameCircleNameEmptyError => 'サークル名を入力してください';

  @override
  String get nameCircleNameTooLongError => '名前は50文字以内で入力してください';

  @override
  String get nameCircleSharingInfo =>
      'このサークルのメンバーは、互いの位置情報と、互いの公開の名前と写真を見られます。あなたの名前と写真は Nostr ネットワーク上で公開されており、このサークルの中だけのものではありません。このサークルは参加中のほかのサークルとは分離されているため、メンバーがあなたのほかのサークルやそのメンバーを見ることはできません。';

  @override
  String get nameCircleCreateCta => 'サークルを作成';

  @override
  String get nameCircleStageCreatingGroup => '安全なグループを作成しています...';

  @override
  String get nameCircleStageComplete => '完了しました！';

  @override
  String nameCircleProgressSemantics(String stage) {
    return '作成の進捗: $stage';
  }

  @override
  String nameCirclePercentComplete(int percent) {
    final intl.NumberFormat percentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String percentString = percentNumberFormat.format(percent);

    return '$percentStringパーセント完了';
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
          'サークル「$name」を作成しました。招待のうち、これまでに送信したのは$totalString件中$sentString件です。Haven は、最長で四日間、残りの招待の送信を続けます。Haven を開いている間に加え、Haven に共有の自動再開が許可されている場合は、バックグラウンドでも送信します。その期間が過ぎても参加していない人がいれば、その人を削除してから、もう一度追加してください。',
      one:
          'サークル「$name」を作成しました。招待のうち、これまでに送信したのは$totalString件中$sentString件です。Haven は、最長で四日間、その招待の送信を続けます。Haven を開いている間に加え、Haven に共有の自動再開が許可されている場合は、バックグラウンドでも送信します。その期間が過ぎても相手が参加していなければ、その人を削除してから、もう一度追加してください。',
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
      other: 'サークル「$name」を作成しました！招待を$countString件送信しました。',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleIdentityError => '識別情報のエラーです。識別情報の設定をご確認ください。';

  @override
  String get nameCircleCreateError => 'サークルを作成できませんでした。もう一度お試しください。';

  @override
  String nameCircleRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return '同時に参加できるサークルは$limitString個までです。新しく作るには、いずれかのサークルを退出してください。';
  }

  @override
  String get circleCreateRefusedNoLocationRelay =>
      'Haven はこのサークルを作成できません。Haven がサークルに使うリレーはすべて、あなた自身のリレーのリストに現在含まれているか、以前に含まれていたため、どのリレーもこのサークルを中継できません。';

  @override
  String get circleCreateRefusedCircleFull =>
      '選んだ全員で新しいサークルを始めることはできません。何も送信されず、サークルは作成されませんでした。選ぶ人を減らして始めると、うまくいくかもしれません。';

  @override
  String get circleCreateRefusedCircleFullOne =>
      'この人と新しいサークルを始めることはできません。何も送信されず、サークルは作成されませんでした。';

  @override
  String addMemberTitle(String circleName) {
    return '$circleName に追加';
  }

  @override
  String get addMemberInfo =>
      '相手が承認すると、その時点から先の全員の位置情報が見えるようになります。参加前に送られたものが見えることはありません。また、このサークルにすでにいる全員の公開鍵も見えるようになります。';

  @override
  String get addMemberAlreadyInCircle => 'すでにこのサークルのメンバーです';

  @override
  String addMemberSendInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '招待を送信',
    );
    return '$_temp0';
  }

  @override
  String addMemberSendingInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '招待を送信しています...',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentToCircle(int count, String circleName) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$circleName に招待を送信しました',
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
          '$circleName への招待のうち、これまでに送信したのは$totalString件中$sentString件です。Haven は、最長で四日間、残りの招待の送信を続けます。Haven を開いている間に加え、Haven に共有の自動再開が許可されている場合は、バックグラウンドでも送信します。その期間が過ぎても参加していない人がいれば、その人を削除してから、もう一度追加してください。',
      one:
          '$circleName への招待のうち、これまでに送信したのは$totalString件中$sentString件です。Haven は、最長で四日間、その招待の送信を続けます。Haven を開いている間に加え、Haven に共有の自動再開が許可されている場合は、バックグラウンドでも送信します。その期間が過ぎても相手が参加していなければ、その人を削除してから、もう一度追加してください。',
    );
    return '$_temp0';
  }

  @override
  String addMemberReinviteNeeded(String circleName) {
    return 'Haven はその人に $circleName への招待を送信できません。その人をいったん削除してから、もう一度追加してください。';
  }

  @override
  String get memberCannotReceiveInvitations =>
      '選んだ人の中に招待の送信先が見つからない人がいたため、Haven は全員を招待できません。招待を受け取れる状態になっているか、選んだ人たちにアプリを確認してもらってから、もう一度お試しください。';

  @override
  String get addMemberCircleFull => 'このサークルには、この人が入る余裕がないため、誰も追加されませんでした。';

  @override
  String get addMemberCircleFullSeveral =>
      'このサークルには、選んだ人全員が入るだけの余裕がないため、誰も追加されませんでした。選ぶ人を減らせば、入れるかもしれません。';

  @override
  String get missedInvitationsShowWho => '相手を表示';

  @override
  String missedInvitationsTitle(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '送信できなかった招待',
    );
    return '$_temp0';
  }

  @override
  String get addMemberError => 'メンバーを追加できませんでした。もう一度お試しください。';

  @override
  String get qrScannerTitle => 'QRコードをスキャン';

  @override
  String get qrScannerToggleFlash => 'フラッシュの切り替え';

  @override
  String get qrScannerSwitchCamera => 'カメラの切り替え';

  @override
  String get qrScannerInstruction => 'QRコードを枠の中に合わせてください';

  @override
  String get qrScannerScanning => 'スキャン中...';

  @override
  String get qrScannerCameraDenied =>
      'QRコードをスキャンするには、Haven にカメラへのアクセスを許可する必要があります。設定から許可できます。';

  @override
  String get qrScannerCameraUnavailable => '現在、カメラを使用できません。';

  @override
  String get circleMemberNoRecentLocation => '最近の位置情報はありません';

  @override
  String get circleMemberRemoveTooltip => 'サークルから削除';

  @override
  String circleMemberRemoveDialogTitle(String name) {
    return '$name をサークルから削除しますか？';
  }

  @override
  String get circleMemberRemoveDialogBody =>
      'サークルの残りのメンバーが追いついた時点で、その人はこのサークルの新しいものを読めなくなります。通常は数分のうちですが、そのときオフラインだった人がいると、もっと時間がかかります。すでに受け取ったものは、相手の端末に残ります。元に戻すには、あらためて招待する必要があります。';

  @override
  String get circleMemberRemoveConfirm => '削除';

  @override
  String circleMemberRemoveInProgress(String name) {
    return '$name を削除しています…';
  }

  @override
  String circleMemberRemoveSuccess(String name) {
    return '$name をサークルから削除しました';
  }

  @override
  String circleMemberRemoveError(String name) {
    return '$name を削除できませんでした。変更はありません。接続を確認して、もう一度お試しください。';
  }

  @override
  String circleMemberRemoveAwaitingAnnouncement(String name) {
    return '$name の削除を引き続き進めています。リレーの確認を待っているところです。完了するまで、このサークルとは何も共有されません。';
  }

  @override
  String get circleMemberAdmin => '管理者';

  @override
  String get circleMemberHintNoLocation => '位置情報がありません';

  @override
  String get circleMemberHintMember => 'メンバー';

  @override
  String get circleMemberHintTapToCenter => 'タップすると地図をその位置に合わせます';

  @override
  String get pendingMemberRetryTooltip => '確認を再試行';

  @override
  String get pendingMemberRemoveTooltip => 'リストから削除';

  @override
  String get pendingMemberValidating => '確認中';

  @override
  String get pendingMemberValid => '有効';

  @override
  String get pendingMemberWarning => '警告';

  @override
  String get pendingMemberCheckingAvailability => '利用可能か確認しています...';

  @override
  String get pendingMemberReadyToInvite => '招待できます';

  @override
  String get pendingMemberNeedsUpdate => '相手が Haven をアップデートするか、開く必要があります';

  @override
  String get memberKeyPackageStale =>
      'Haven は現在この人を招待できません。Haven を開いてもらってから、もう一度お試しください。';

  @override
  String get memberSearchHint => '公開鍵を入力...';

  @override
  String get memberSearchPasteTooltip => 'クリップボードから貼り付け';

  @override
  String get memberSearchAddTooltip => 'メンバーを追加';

  @override
  String get memberSearchScanTooltip => 'QRコードをスキャン';

  @override
  String get memberSearchHelper => '連絡先に公開鍵またはQRコードを教えてもらってください';

  @override
  String get memberSearchNoValidId => '有効な公開鍵が見つかりませんでした';

  @override
  String get memberSearchAlreadyAdded => 'このメンバーはすでに追加されています';

  @override
  String get memberPickerSectionRoster => 'あなたのサークルのメンバー';

  @override
  String get memberPickerTierRoster => 'あなたのサークルのメンバーです';

  @override
  String get memberPickerNoMatches => 'あなたのサークルには一致するメンバーがいません';

  @override
  String get memberPickerLoading => 'あなたのサークルのメンバーを読み込んでいます';

  @override
  String get memberPickerDirectoryUnavailable => '今はあなたのサークルのメンバーを読み込めません';

  @override
  String memberPickerMatchesAnnouncement(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '一致するメンバー: $countString人';
  }

  @override
  String get memberPickerReasonSelf => 'これはあなた自身の公開鍵です';

  @override
  String get memberPickerReadPublicKey => '公開鍵を読み上げる';

  @override
  String get memberPickerSectionRecent => '最近あなたのサークルにいた人';

  @override
  String get memberPickerTierRecent => '最近あなたのサークルにいました';

  @override
  String get memberPickerNicknameNote => 'あなたが設定したニックネームで、相手が公開している名前ではありません';

  @override
  String memberPickerCollisionCircleLabel(String circleName) {
    return 'サークル: $circleName';
  }

  @override
  String get memberPickerStrangerLookingUp => '公開プロフィールを調べています…';

  @override
  String get memberPickerStrangerNotFound => '公開されている名前は見つかりませんでした';

  @override
  String memberPickerStrangerFoundAnnouncement(String name) {
    return '公開されている名前: $name';
  }

  @override
  String selectedMembersMore(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'ほか$countString人';
  }

  @override
  String get invitationCardHeading => 'サークルへの招待';

  @override
  String invitationCardSemantics(String inviter) {
    return 'サークルへの招待が $inviter から届いています';
  }

  @override
  String invitationCardInvitedBySemantics(String inviter) {
    return '公開鍵 $inviter からの招待';
  }

  @override
  String invitationCardInvitedBy(String inviter) {
    return '招待者: $inviter';
  }

  @override
  String get invitationCardNicknameNote => 'あなたが設定したニックネームで、相手が公開している名前ではありません';

  @override
  String get invitationCardJustNow => 'たった今';

  @override
  String invitationCardDaysAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '$countString日前';
  }

  @override
  String invitationCardHoursAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '$countString時間前';
  }

  @override
  String invitationCardMinutesAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '$countString分前';
  }

  @override
  String get invitationCardDecline => '辞退';

  @override
  String get invitationCardAccept => '承認';

  @override
  String get invitationAcceptedSnack => '招待を承認しました';

  @override
  String get invitationDeclinedSnack => '招待を辞退しました';

  @override
  String get invitationAcceptError => '招待を承認できませんでした。もう一度お試しください。';

  @override
  String invitationNeedsNewInviteError(String name) {
    return 'この招待はもう使用できません。$name に改めて招待してもらってください。その前に、相手が Haven をアップデートする必要があるかもしれません。';
  }

  @override
  String get rejoinDialogTitle => 'このサークルに再参加しますか？';

  @override
  String rejoinDialogBody(String inviterName, String circleName) {
    return '$inviterName から「$circleName」に招待されましたが、このサークルはすでにこの端末にあります。サークルから外されたあとで再び招待された場合に起こることがあります。再参加すると、この端末にあるサークルのデータが置き換えられます。「辞退」を選ぶとこの招待は終了し、元に戻せません。「キャンセル」を選ぶと、招待はあとで使えるように残ります。';
  }

  @override
  String rejoinDialogBodyUnnamed(String circleName) {
    return '「$circleName」に招待されましたが、このサークルはすでにこの端末にあります。サークルから外されたあとで再び招待された場合に起こることがあります。再参加すると、この端末にあるサークルのデータが置き換えられます。「辞退」を選ぶとこの招待は終了し、元に戻せません。「キャンセル」を選ぶと、招待はあとで使えるように残ります。';
  }

  @override
  String get rejoinDialogConfirm => '再参加する';

  @override
  String invitationRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return '同時に参加できるサークルは$limitString個までです。この招待はそのまま残るので、いずれかのサークルを退出してから承認してください。';
  }

  @override
  String get invitationOwnChangeUnresolvedError =>
      'この招待はまだ承認できません。この端末がサークルに加えた変更が、まだリレーによる確認を待っています。招待はそのまま残ります。あとで承認できます。';

  @override
  String get invitationDeclineError => '招待を辞退できませんでした。もう一度お試しください。';

  @override
  String get circleSelectorLabel => 'サークルの選択';

  @override
  String get circleSelectorPlaceholder => 'サークルを選択';

  @override
  String get circleSelectorNewCircle => '新しいサークル';

  @override
  String get circleSelectorLoadError => 'サークルを読み込めませんでした';

  @override
  String get circleSelectorStillLoading => 'まだ読み込み中…';

  @override
  String get circleSelectorExpandedAnnouncement => 'サークルの一覧を開きました';

  @override
  String get circleSelectorCollapsedAnnouncement => 'サークルの一覧を閉じました';

  @override
  String get circleDetailsButtonTooltip => 'サークルの詳細';

  @override
  String get circleDetailsTitle => 'サークルの詳細';

  @override
  String circleDetailsMembersWithEpoch(String members, int epoch) {
    final intl.NumberFormat epochNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String epochString = epochNumberFormat.format(epoch);

    return '$members・エポック$epochString';
  }

  @override
  String circleDetailsMetaWithExpiry(String meta, String expiry) {
    return '$meta・位置情報の有効期限$expiry';
  }

  @override
  String circleDetailsExpiryMinutesShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString分',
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
      other: '$countString秒',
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
      other: '約$countString分',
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
      other: '$countString秒',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySemantics(String meta, String expiry) {
    return '$meta。Haven はリレーに対し、あなたがこのサークルに送る位置情報の更新を$expiry後に破棄するよう求めます。';
  }

  @override
  String get circleDetailsRelaysHeading => 'このサークルのリレー';

  @override
  String get circleDetailsNoRelays => '（記録なし）';

  @override
  String get circleDetailsRelaysNote =>
      'このサークルの暗号化された更新は、これらのリレーを経由します。リレーはサークルの作成時に決まり、Haven ではまだ変更できません。あなたのリレーのリストを編集しても、これらには影響しません。';

  @override
  String get circleDetailsAddMember => 'メンバーを追加';

  @override
  String get circleDetailsLeaveCircle => 'サークルを退出';

  @override
  String get circleDetailsLeavingInProgress => 'サークルを退出しています…';

  @override
  String get leaveCircleDialogTitle => 'サークルを退出';

  @override
  String get leaveCircleDialogBody =>
      'このサークルを退出しますか？メンバーへの位置情報の送信は止まり、メンバーの位置情報も見えなくなります。最後に送った位置は、最大で1日ほど相手の端末に残ります。この操作は元に戻せません: 再び参加するには、新しい招待が必要になります。';

  @override
  String get leaveDisbandedCircleDialogBody =>
      'このサークルは終了したため、今後は何も共有されません。退出すると、このサークルはこの端末から削除されます。';

  @override
  String get leaveRemovedCircleDialogBody =>
      'このサークルのメンバーではなくなったため、このサークルとは何も共有されていません。退出すると、この端末からサークルが削除されます。';

  @override
  String get leaveCircleDialogAdminNote =>
      'あなたはこのサークルの管理者です。あなたが退出する前に、サークルが引き続き機能するよう、Haven はほかのメンバーを管理者にしようと試みます。';

  @override
  String get leaveCircleConfirm => '退出';

  @override
  String get leaveCircleIdentityUnavailable => '識別情報を利用できません';

  @override
  String get leaveCircleSuccess => 'サークルを退出しました';

  @override
  String get leaveCircleError => 'サークルを退出できませんでした';

  @override
  String get legacyCircleRecreateCta => 'サークルを再作成';

  @override
  String get storageResetTitle => 'Haven がアップデートされました';

  @override
  String get storageResetKept => 'あなたの識別情報は変わっていません。すでに公開したプロフィールもそのまま残ります。';

  @override
  String get storageResetLost =>
      'Haven の新しい暗号化エンジンに移行するため、このアップデートより前に作成されたサークルは削除されました。サークルを再作成し、メンバーを改めて招待してください。このアップデートより前に相手に付けたニックネームと、その時点で保存が完了していなかったプロフィールの変更も削除されました。';

  @override
  String get storageResetRelays =>
      'このアップデートで、リレーの設定は Haven のデフォルトにリセットされました。続けるか、リレー設定から戻るまでこの設定は公開されないので、先に自分のリレーを追加できます。';

  @override
  String get storageResetContinue => '続ける';

  @override
  String get storageResetOpenRelaySettings => 'リレー設定';

  @override
  String get storageResetAcknowledgeFailed =>
      'Haven は回答を保存できませんでした。保存されるまで、Haven はリレーの設定も招待用の鍵も公開しないため、まだ誰もあなたを招待できません。もう一度お試しください。そのままにすると、次に Haven を開いたときに改めて確認されます。';

  @override
  String get circlesPanelCollapsedAnnouncement => 'サークルパネルを閉じました';

  @override
  String get circlesPanelExpandedAnnouncement => 'サークルパネルを開きました';

  @override
  String get circlesPanelSlightlyOpenAnnouncement => 'サークルパネルを少し開きました';

  @override
  String get circlesPanelHalfOpenAnnouncement => 'サークルパネルを半分開きました';

  @override
  String get circleMemberAnnouncementSelf => 'あなた';

  @override
  String get circleMemberAnnouncementFallback => 'メンバー';

  @override
  String get invitationsRefreshTooltip => '招待を更新';

  @override
  String get invitationsLoadError => '招待を読み込めませんでした';

  @override
  String invitationsNoticeRefused(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '受信トレイのリレー$countString件が、あなた宛ての招待の読み取りを Haven に許可しませんでした。それらのリレーにだけ送られた招待は、あなたに届きません。リレー設定で、それらのリレーを削除するか、別のリレーを追加してください。',
      one:
          '受信トレイのリレー1件が、あなた宛ての招待の読み取りを Haven に許可しませんでした。そのリレーにだけ送られた招待は、あなたに届きません。リレー設定で、そのリレーを削除するか、別のリレーを追加してください。',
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
      other: '招待が$countString件届きましたが、この端末に保存できませんでした。',
    );
    return '$_temp0';
  }

  @override
  String get invitationsNoticeOffline =>
      'Haven は受信トレイのリレーに接続できなかったため、新しい招待はまだ表示できません。';

  @override
  String get invitationsNoticeIncomplete =>
      'Haven は受信トレイのリレーをすべて確認し終えられなかったため、まだ表示されていない招待があるかもしれません。';

  @override
  String get invitationsNoticeOpenRelaySettings => 'リレー設定';

  @override
  String get invitationsEmptyTitle => '招待はありません';

  @override
  String get invitationsEmptyMessage => '誰かがあなたをサークルに招待すると、ここに表示されます。';

  @override
  String get refreshRingSemanticNoInbox => '受信トレイが未設定です。タップでリレー設定を開きます';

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
      other: '$totalString 件中 $checkedString 件のリレーを確認しました',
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
      other: 'すべての $totalString 件のリレーで招待を確認しました',
      one: 'リレーで招待を確認しました',
    );
    return '$_temp0';
  }

  @override
  String get refreshRingSemanticInboxNone => 'どのリレーでも招待を確認できませんでした';

  @override
  String refreshRingSemanticInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return '$totalString 件中 $okString 件のリレーで招待を確認しました';
  }

  @override
  String get refreshRingAnnouncementChecking => 'リレーを確認しています';

  @override
  String get refreshRingAnnouncementInboxAll => 'すべてのリレーで招待を確認しました';

  @override
  String refreshRingAnnouncementInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return '$totalString 件中 $okString 件のリレーで招待を確認しました';
  }

  @override
  String get refreshRingAnnouncementInboxNone => 'どのリレーでも招待を確認できませんでした';

  @override
  String get refreshRingAnnouncementNoInbox => '受信トレイが未設定です';

  @override
  String get identityTitle => '識別情報';

  @override
  String get identityLoadError => '識別情報の読み込み中に問題が発生しました。もう一度お試しください。';

  @override
  String get identityMissingTitle => '識別情報がありません';

  @override
  String get identityMissingMessage =>
      '識別情報が失われています。Haven を引き続き使うには、新しく設定してください。';

  @override
  String get identitySetUpCta => '識別情報を設定';

  @override
  String get identityUnreadableTitle => '識別情報はまだ利用できません';

  @override
  String get identityUnreadableMessage =>
      'Haven は現在、この端末であなたの識別情報を読み取れません。これは識別情報が失われたという意味ではありません。Haven は読み取りを試み続け、読み取れるようになり次第、ここに表示します。';

  @override
  String get identityPublicKeyQrTitle => '公開鍵のQRコード';

  @override
  String get identityPublicKeyQrSubtitle => 'ほかの人があなたをサークルに招待する方法';

  @override
  String get identityAdvancedTitle => '詳細設定';

  @override
  String get identityAdvancedSubtitle => '公開鍵、秘密鍵、削除';

  @override
  String get profileIsPublicNoticeTitle => 'プロフィールは公開されます';

  @override
  String get profileIsPublicNoticeBody =>
      'あなたの表示名と写真は、サークルのメンバーだけでなく、Nostr ネットワーク上の誰からも見えます。公開しても差し支えないものだけを共有してください。';

  @override
  String get identityAdvancedExportError => '秘密鍵を書き出せませんでした。もう一度お試しください。';

  @override
  String get identityAdvancedDeleteTitle => '識別情報を削除しますか？';

  @override
  String get identityAdvancedDeleteBody =>
      'これにより、この端末から識別情報とすべてのサークルのデータが削除されます。その識別情報ですでに公開したものは、そのまま残ります: 名前と鍵はそれらを保持しているリレーに、写真はアップロードされたどの画像サーバーにも残り続けます。あとでこの識別情報を復元したい場合は、秘密鍵をバックアップ済みであることを必ず確認してください。';

  @override
  String get identityAdvancedDeleteConfirm => '削除';

  @override
  String get identityAdvancedDeletedSnack => '識別情報を削除しました';

  @override
  String get identityAdvancedDeleteError => '識別情報を削除できませんでした。もう一度お試しください。';

  @override
  String get identityAdvancedDeletingProgress => '識別情報を削除しています…';

  @override
  String identityAdvancedCopiedToClipboard(String label) {
    return '$labelをクリップボードにコピーしました';
  }

  @override
  String get identityAdvancedSecretCopiedWarning =>
      '秘密鍵をコピーしました。警告: ほかのアプリがクリップボードを読み取れる場合があります。安全な場所に貼り付け、クリップボードを消去してください。';

  @override
  String get identityAdvancedMissingBody => '識別情報が設定されていません。';

  @override
  String get identityAdvancedPublicKeyLabel => '公開鍵';

  @override
  String get identityAdvancedPublicKeyHexLabel => '公開鍵（hex）';

  @override
  String get identityAdvancedCopyValue => '公開鍵';

  @override
  String get identityAdvancedCopyPublicKeyTooltip => '公開鍵をコピー';

  @override
  String get identityAdvancedCopyHexTooltip => 'hex をコピー';

  @override
  String get identityAdvancedSecretKeyTitle => '秘密鍵';

  @override
  String get identityAdvancedSecretKeyWarning =>
      '秘密鍵があれば、あなたの識別情報に完全にアクセスできます。誰にも絶対に共有しないでください。';

  @override
  String get identityAdvancedRevealSecretKey => '秘密鍵を表示';

  @override
  String get identityAdvancedHideSecretKey => '秘密鍵を隠す';

  @override
  String get identityAdvancedCopySecretKeyTooltip => '秘密鍵をコピー';

  @override
  String get identityAdvancedDeleteIdentityCta => '識別情報を削除';

  @override
  String get qrCodeLoadError => '公開鍵の読み込み中に問題が発生しました。もう一度お試しください。';

  @override
  String get qrCodeYourPublicKeyLabel => 'あなたの公開鍵';

  @override
  String get qrCodeWhatIsThisTitle => 'これは何ですか？';

  @override
  String get qrCodeExplainerKeys =>
      'Haven は Nostr というオープンなネットワーク上で動いています。その背後に企業のアカウントや登録はありません。あなたの識別情報は、ただ1組の鍵です。あなただけが持つ秘密鍵と、そこから作られるこの公開鍵です。';

  @override
  String get qrCodeExplainerUsername =>
      'あなたの公開鍵は、共有しても安全なユーザー名のように働きます。人々はこのコードをスキャンするか、あなたの公開鍵を貼り付けて、あなたをサークルに招待します。これを共有しても、あなたの居場所が明らかになることはありません。あなたの表示名と写真はすでに公開されているので、これによって新たに分かることはありません。';

  @override
  String get displayNameCardTitle => '表示名';

  @override
  String get displayNameCardLoadError => '表示名を読み込めませんでした。後でもう一度お試しください。';

  @override
  String get displayNameCardHint => '表示名を入力してください';

  @override
  String get displayNameCardSavedLabel => '表示名を保存済み';

  @override
  String get displayNameCardSaveLabel => '表示名を保存';

  @override
  String get displayNameCardSavingLabel => '表示名を保存しています';

  @override
  String get displayNameCardRetryLabel => '保存に失敗しました。再試行';

  @override
  String get displayNameCardSavedAnnouncement => '表示名を保存しました';

  @override
  String get displayNameCardSaveFailedAnnouncement => '保存に失敗しました。もう一度お試しください';

  @override
  String get npubQrCopiedSnack => '公開鍵をクリップボードにコピーしました';

  @override
  String get npubQrCopyButton => '公開鍵をコピー';

  @override
  String get circleMemberPublicKeyCopied => '公開鍵をクリップボードにコピーしました';

  @override
  String get circleMemberCopyPublicKeyHint => '公開鍵をコピー';

  @override
  String get circleMemberSetNicknameMenuItem => 'ニックネームを設定';

  @override
  String get circleMemberCopyPublicKeyMenuItem => '公開鍵をコピー';

  @override
  String get memberProfileRefreshErrorGeneric =>
      'プロフィールを更新できませんでした。もう一度お試しください。';

  @override
  String get memberDetailSheetTitle => 'メンバーの詳細';

  @override
  String get memberNicknameSheetHint => 'ニックネームを入力してください';

  @override
  String get memberNicknameSheetLabel => 'ニックネーム';

  @override
  String get memberNicknameSheetSave => 'ニックネームを保存';

  @override
  String get memberNicknameSheetClear => 'ニックネームを消去';

  @override
  String get memberNicknameSheetSavedAnnouncement => 'ニックネームを保存しました';

  @override
  String get memberNicknameSheetClearedAnnouncement => 'ニックネームを消去しました';

  @override
  String get memberNicknameSheetSavedLabel => 'ニックネームを保存済み';

  @override
  String get memberNicknameSheetNoneLabel => 'ニックネーム未設定';

  @override
  String get memberNicknameSheetSavingLabel => 'ニックネームを保存しています';

  @override
  String get memberNicknameSheetRetryLabel => 'ニックネームを保存できませんでした。再試行';

  @override
  String get memberNicknameSheetSaveFailedAnnouncement =>
      'ニックネームを保存できませんでした。もう一度お試しください';

  @override
  String get npubQrScanLabel => 'スキャンして追加';

  @override
  String get npubQrSemanticsLabel => 'あなたの公開鍵のQRコード';

  @override
  String get photoHeaderRemoveTitle => 'プロフィール写真を削除しますか？';

  @override
  String get photoHeaderRemoveBody =>
      'これにより、あなたの公開プロフィールから写真が外されます。画像ファイルはアップロードされたどのサーバーにもそのまま残り、ほかの人がすでにダウンロードしたコピーも、その人たちの手元に残ります。';

  @override
  String get photoHeaderEditPhoto => '写真を編集';

  @override
  String get photoHeaderRemove => '削除';

  @override
  String get photoHeaderViewPhotoSemantics => 'プロフィール写真を表示';

  @override
  String get photoHeaderAddPhotoSemantics => 'プロフィール写真を追加';

  @override
  String get photoHeaderChangePhotoSemantics => 'プロフィール写真を変更';

  @override
  String get avatarPickerPhotoUpdatedAnnouncement => '写真を更新しました。';

  @override
  String get avatarPickerPhotoRemoved => '写真を削除しました。';

  @override
  String get avatarPickerRemoveError => '写真を削除できませんでした。もう一度お試しください。';

  @override
  String get avatarPickerUpdateError => '写真を更新できませんでした。もう一度お試しください。';

  @override
  String get avatarPickerCropTitle => '写真を切り抜く';

  @override
  String get avatarPickerCropDone => '完了';

  @override
  String get avatarPickerCropCancel => 'キャンセル';

  @override
  String get avatarFullscreenClose => '閉じる';

  @override
  String get avatarFullscreenSemantics => 'プロフィール写真、全画面';

  @override
  String get avatarFullscreenLoadError => '写真を読み込めませんでした';

  @override
  String get mapLocationOffMessage => '位置情報をオンにすると、地図上で自分とサークルのメンバーを確認できます。';

  @override
  String get mapGettingLocation => '位置情報を取得しています...';

  @override
  String get mapLocationOffTitle => '位置情報がオフです';

  @override
  String get mapLocationErrorTitle => '位置情報のエラー';

  @override
  String get mapLocationUnavailable => '位置情報を一時的に取得できません';

  @override
  String get mapLocationNoPermissionTitle => 'Haven が位置情報を使用できません';

  @override
  String get mapLocationSharingStoppedServiceOff =>
      'この端末で位置情報がオフになったため、サークルへの共有を停止しました。位置情報をオンにすると再開します。';

  @override
  String get mapLocationSharingStoppedPermission =>
      'Haven に位置情報の使用が許可されていないため、共有を停止しました。使用を許可すると再開します。';

  @override
  String get mapLocationSharingStoppedPermissionSettings =>
      '端末の設定で Haven の位置情報の使用が許可されていないため、共有を停止しました。設定で許可すると再開します。';

  @override
  String get mapLocationSharingStoppedBoth =>
      '位置情報の共有を停止しました。この端末で位置情報をオンにし、Haven に使用を許可してください。';

  @override
  String get mapLocationSharingStoppedUnknown =>
      '位置情報を取得できなくなったため、共有を停止しました。位置情報がオンか、Haven に使用が許可されているかをご確認ください。';

  @override
  String get mapLocationAccessRestoredAnnouncement =>
      '位置情報が使えるようになりました。共有を再開しています';

  @override
  String get clockSkewTitle => 'この端末の時刻が正しくありません';

  @override
  String get clockSkewBodyRejected =>
      'Haven が送信するデータにはこの端末の時刻が付きますが、リレーがその時刻を受け付けていません。そのため、あなたの位置情報がサークルに届かなかったり、ほかの人があなたを招待できなかったりする可能性があります。解決するには、端末の設定で日付と時刻の自動設定をオンにしてください。';

  @override
  String get clockSkewBodyBehind =>
      'この端末の時刻がサークルのほかのメンバーより遅れているため、送信した位置情報の有効期限が早く切れ、サークルのメンバーがその一部またはすべてを見逃すことがあります。端末の設定で日付と時刻の自動設定をオンにしてください。';

  @override
  String get clockSkewResolvedAnnouncement => '時刻の問題は解消しました。';

  @override
  String get clockSkewTitleDisagreement => 'いずれかのサークルに時刻が正しくない端末があります';

  @override
  String get clockSkewBodyDisagreement =>
      'この端末の時刻と、別のメンバーの端末の時刻が2分以上ずれています。もし間違っているのがこの端末の時刻であれば、送信する位置情報が誰にも見られないまま有効期限が切れるおそれがあります。少なくともこの端末が原因ではないことを確かめるには、端末の設定で日付と時刻の自動設定をオンにしてください。';

  @override
  String get clockSkewDisagreementResolvedAnnouncement => '時刻の警告が消えました';

  @override
  String get sharingHealthTitleStopped => '位置情報の共有が停止しました';

  @override
  String get sharingHealthTitleNotSending => '自分の位置情報が共有されていません';

  @override
  String get sharingHealthTitleNotReceiving => 'ほかのメンバーの位置情報が届いていません';

  @override
  String sharingHealthNoUpdatesMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '約$countString分間、更新なし',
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
      other: '約$countString時間、更新なし',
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
      other: '約$countString日間、更新なし',
    );
    return '$_temp0';
  }

  @override
  String get sharingHealthRepairAction => '修復';

  @override
  String get sharingHealthRepairScheduled =>
      'このサークルへのほかの変更が届き終わるのを待ってから、Haven がこのサークルを修復します。ほかのメンバーには、それぞれの端末が修復を受け取ってから反映されます。';

  @override
  String get sharingHealthRepairNothingToDo =>
      '今のところ修復は必要ありません。Haven が自動で試し続けます。';

  @override
  String get sharingHealthRepairUnresolvedAnnouncement => '位置情報の共有はまだ復旧していません';

  @override
  String get sharingHealthResumedAnnouncement => '位置情報の共有が復旧しました';

  @override
  String get sharingHealthTitleQuarantined => 'Haven は現在このサークルを開くことができません';

  @override
  String get sharingHealthBodyQuarantined =>
      'この端末でサークルを読み込む際に問題が発生しました。サークルは削除されていません。';

  @override
  String get sharingHealthTitleDisbanded => 'このサークルは終了しました';

  @override
  String get sharingHealthBodyDisbanded =>
      '管理者がこのサークルを終了したため、今後は何も共有されません。この端末から削除するには、サークルを退出してください。';

  @override
  String get sharingHealthTitleRemoved => 'このサークルのメンバーではなくなりました';

  @override
  String get sharingHealthBodyRemoved =>
      'このサークルとは、もう何も共有されていません。再び招待された場合は、その招待を承認するとサークルが元に戻ります。この端末から削除するには、サークルを退出してください。';

  @override
  String get sharingHealthQuarantineRetryHint => 'このサークルの読み込みを再試行します';

  @override
  String get sharingHealthQuarantineRetryFailedAnnouncement =>
      'Haven はまだこのサークルを開くことができません。';

  @override
  String get sharingHealthTitleUnrecoverable => 'このサークルは、この端末では動作しなくなりました';

  @override
  String get sharingHealthBodyUnrecoverable =>
      'この端末では、Haven はこのサークルで更新を送受信できなくなりました。このサークルの管理者の誰かに、あなたをいったん削除してから、もう一度追加してもらってください。誰にもできない場合は、同じメンバーで新しいサークルを作成してください。';

  @override
  String get sharingHealthTitleStalled => 'Haven はこのサークルの更新を読み取れません';

  @override
  String get sharingHealthBodyStalled =>
      'この端末はサークルへの変更を見逃したようで、リレー上でもそれを見つけられませんでした。このサークルの管理者の誰かに、あなたをいったん削除してから、もう一度追加してもらってください。誰にもできない場合は、同じメンバーで新しいサークルを作成してください。';

  @override
  String get sharingHealthTitlePaused => 'Haven はこのサークルを一時停止しました';

  @override
  String get sharingHealthBodyCollision =>
      'Haven はこの端末でこのサークルに問題を見つけたため、あなたの位置情報のプライバシーを守るために、このサークルとの共有を停止しました。これを解決するには、サークルを退出するしかありません。再び参加するには、新しい招待が必要になります。';

  @override
  String get sharingHealthBodyCannotCheck =>
      'Haven はこの端末でこのサークルを確認できなかったため、あなたの位置情報のプライバシーを守るために、このサークルとの共有を一時停止しました。確認は Haven が自動的にやり直します。';

  @override
  String get sharingHealthTitleLeaving => 'このサークルを退出しています';

  @override
  String get sharingHealthBodyLeaving =>
      'Haven が退出を完了するまで、このサークルとは何も共有されません。完了までに一日ほどかかることがあります。完了すると、サークルはこの端末から消えます。';

  @override
  String get sharingHealthBodyRemovalUnmade =>
      'あなたが指示した削除が行われなかったため、削除しようとした相手に位置情報が見られないよう、Haven はこのサークルへのあなたの位置情報の共有を一時停止しました。';

  @override
  String get sharingHealthBodyRemovalUnmadeNoNotice =>
      'あなたが指示した削除が行われなかったため、削除しようとした相手に位置情報が見られないよう、Haven はこのサークルへのあなたの位置情報の共有を一時停止しました。誰がまだサークルにいるかは、メンバーの一覧を開くと確認できます。';

  @override
  String get sharingHealthBodyDepartureDue =>
      'このサークルを退出した人がいますが、その退出の処理がまだ完了していません。完了するまで、Haven はこのサークルにあなたの位置情報を共有しません。';

  @override
  String get sharingHealthTitleBackgroundPaused => 'このサークルのバックグラウンド共有は一時停止中です';

  @override
  String get sharingHealthBodyAwaitsForeground =>
      'Haven がバックグラウンドにある間に、このサークルのリレーが変わりました。Haven は、アプリを開いている間に切り替えを完了します。Haven に共有の自動再開が許可されている場合は、バックグラウンドでも完了します。それまでは、このサークルとの共有はバックグラウンドでは行われません。';

  @override
  String get sharingHealthBodyAwaitingRelays =>
      'このサークルへの変更が、リレーによる確認を待っています。確認されるまでの間、Haven はこのサークルにあなたの位置情報を送信せず、このサークルからの新しい位置情報も表示しません。Haven は、アプリを開いている間、試み続けます。Haven に共有の自動再開が許可されている場合は、バックグラウンドでも試み続けます。';

  @override
  String get sharingHealthTitleRelaysRequireAuth =>
      'このサークルのリレーは、Haven のメッセージを受け付けません';

  @override
  String get sharingHealthBodyRelaysRequireAuth =>
      'このサークルのリレーは、リレーに対して認証を行うアプリからのメッセージしか受け付けません。Haven は、サークルのメッセージを送信するときに認証を行いません。認証を行うと、誰が送信しているのかがリレーに知られてしまうからです。そのため、あなたの位置情報や変更は、このサークルに届きません。同じメンバーとの共有を続けるには、新しいサークルを作成してください。';

  @override
  String get sharingHealthBodyAcknowledged =>
      'このサークルへの変更をリレーが受け付け、Haven がその反映を仕上げているところです。それまで、このサークルの更新は保留されます。';

  @override
  String get sharingHealthBodyStagedWithoutRecord =>
      'このサークルへの変更を保存できなかったため、送信されませんでした。Haven は遅くとも次回の起動時にこれを解消します。それまで、このサークルの更新は保留されます。';

  @override
  String get sharingHealthBodyStoredInput =>
      'この端末には、このサークルの更新で処理できていないものがあります。処理が済むまで、Haven はこのサークルにあなたの位置情報を共有しません。';

  @override
  String get sharingHealthBodySessionHeld =>
      'Haven の前回の接続の終了処理がまだ続いているため、位置情報の共有を一時停止しています。終了すると再開します。端末を再起動すれば、必ず解消します。';

  @override
  String get sharingHealthRepairHintAnyMember =>
      'リレーに接続し直して位置情報の送信をやり直し、このサークルの暗号鍵を新しくすることがあります';

  @override
  String get sharingHealthAttentionAnnouncement =>
      'このサークルの位置情報の共有に確認が必要です。サークルの詳細を開いて理由を確認してください。';

  @override
  String changeNoticeArrivedAnnouncement(String circleName) {
    return 'サークル $circleName の最近の変更について、確認が必要なお知らせがあります。そのサークルの詳細を開いて内容を確認してください。';
  }

  @override
  String get circleDetailsAttentionTooltip => 'サークルの詳細、確認が必要です';

  @override
  String circleRowAttentionSemantics(String circleName) {
    return '$circleName、確認が必要です';
  }

  @override
  String get changeNoticeHeading => 'このサークルの変更';

  @override
  String get changeNoteRemovalUndone =>
      'このサークルへの変更が反映されませんでした。それが誰かを削除する変更だった場合、削除されるはずだった人はまだサークルにいて、このサークルで共有されるものを見ることができます。';

  @override
  String get changeNoteChangeUndone =>
      'このサークルへの変更が反映されなかったため、何も変わっていません。それがあなたの変更で、まだ必要な場合は、もう一度行ってください。';

  @override
  String get changeNoteMayBeOutOfStep =>
      'このサークルへの変更が、この端末の知らないうちにほかのメンバーに届いている可能性があるため、この端末がほかのメンバーと食い違っている可能性があります。';

  @override
  String get changeNoteReinviteOwed =>
      'あなたが招待した人がこのサークルのメンバーとして表示されていますが、Haven がその人への招待を送信できないため、参加できません。その人を削除してから、もう一度追加してください。';

  @override
  String get changeNoteChangeUnrecorded => 'このサークルへの変更を保存できなかったため、送信されませんでした。';

  @override
  String get changeNoteQueuedChangeDropped =>
      'このサークルで実行待ちだった変更は、指示どおりに実行できなくなったため取り消されました。すでに別の方法で行われている可能性があります。';

  @override
  String get changeNoteQueuedChangesHeld => 'このサークルには、まだ実行待ちの変更があります。';

  @override
  String get changeNoteQueuedRemovalDropped =>
      'このサークルであなたが指示した削除は行われませんでした。削除しようとした相手が、まだサークルにいる可能性があります。';

  @override
  String get changeNoteChangeWithdrawn =>
      'ほかのメンバーによるこのサークルへの変更が、あなたの変更のひとつに代わって採用されたため、あなたの変更は行われませんでした。まだ必要な場合は、もう一度行ってください。';

  @override
  String get changeNoteWelcomeOwed =>
      'このサークルへの招待が送信されたことを、Haven は確認できませんでした。招待された人が参加していない場合は、その人を削除してから、もう一度追加して、新しい招待を送信してください。それでもうまくいかない場合は、その人自身が、招待の受信に使うリレーを変更する必要があるかもしれません。';

  @override
  String get changeNoteWelcomeTooLarge =>
      'このサークルへの招待を送信できませんでした。招待された人が招待の受信に使うどのリレーにとっても、招待のサイズが大きすぎるためです。その人をもう一度追加するだけでは解決しません。まず、その人が、より大きなサイズのメッセージを受け付けるリレーで招待を受信できるようにする必要があります。そのあとで、その人を削除してから、もう一度追加してください。';

  @override
  String get changeNoteCircleFull =>
      'このサークルで送信待ちだった招待が取り消されました。その招待で追加される予定だった人全員が入るだけの余裕が、このサークルにはないためです。誰も追加されませんでした。';

  @override
  String get changeNoteUnreadLocation => 'このサークルに最近送られた更新の一部を、この端末で開けませんでした。';

  @override
  String get changeNoticeStillInCircleLabel => 'まだサークルにいる人:';

  @override
  String get changeNoticeRemoveAgain => 'もう一度削除';

  @override
  String get changeNoticeReviewMembers => 'メンバーを確認';

  @override
  String get changeNoticeKeepMembers => 'サークルに残す';

  @override
  String get changeNoticeKeepConfirmTitle => 'サークルに残しますか？';

  @override
  String get changeNoticeKeepConfirmBody =>
      'この削除を理由に、Haven がこのサークルとの共有を一時停止することはなくなります。削除しようとした相手のうち、まだサークルにいる人はそのまま残り、Haven がこのサークルに位置情報を共有するときはいつでも、あなたの位置情報を見ることができます。';

  @override
  String get changeNoticeKeepConfirmAction => '残す';

  @override
  String circleMemberLastSeenMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '最終確認 $countString分前',
    );
    return '$_temp0';
  }

  @override
  String get mapThisLocation => 'この場所';

  @override
  String get mapMemberFallbackName => 'メンバー';

  @override
  String mapOpenInAppleMapsTitle(String label) {
    return '$label を Apple Maps で開きますか？';
  }

  @override
  String get mapOpenInAppleMapsBody =>
      'Apple Maps に送られるのは地図上の座標だけで、名前や識別情報は送られません。';

  @override
  String get mapOpenInAppleMapsConfirm => 'Apple Maps で開く';

  @override
  String get mapOpenMapsError => 'Maps を開けませんでした';

  @override
  String get mapControlsZoomIn => '拡大';

  @override
  String get mapControlsZoomOut => '縮小';

  @override
  String get mapControlsRecenter => '中央に戻す';

  @override
  String get mapControlsRecenterFab => '自分の位置を中央に表示';

  @override
  String get mapAttributionCreditsButton => '地図のクレジットとライセンス';

  @override
  String get userLocationMarkerSemantics => 'あなたの位置マーカー';

  @override
  String userLocationMarkerApproximateSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'あなたのおおよその位置、$countString分前の情報',
      zero: 'あなたのおおよその位置、1分以内の情報',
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
      other: '$countString分前',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerNamedSemantics(String name) {
    return '$name のメンバーマーカー';
  }

  @override
  String get memberMarkerGenericSemantics => 'メンバーマーカー';

  @override
  String memberMarkerLastSeenSemantics(String base, String age) {
    return '$base、最終確認 $age';
  }

  @override
  String memberMarkerOffScreenSemantics(String name, String direction) {
    return '$nameは$direction方向の画面外にいます。タップして表示します';
  }

  @override
  String memberMarkerOffScreenGenericSemantics(String direction) {
    return 'メンバーが$direction方向の画面外にいます。タップして表示します';
  }

  @override
  String get compassNorth => '北';

  @override
  String get compassNorthEast => '北東';

  @override
  String get compassEast => '東';

  @override
  String get compassSouthEast => '南東';

  @override
  String get compassSouth => '南';

  @override
  String get compassSouthWest => '南西';

  @override
  String get compassWest => '西';

  @override
  String get compassNorthWest => '北西';

  @override
  String get commonAdd => '追加';

  @override
  String get addRelaySheetTitleInbox => '受信トレイのリレーを追加';

  @override
  String get addRelaySheetTitleKeyPackage => 'KeyPackage リレーを追加';

  @override
  String get addRelaySheetTitleProfile => 'プロフィールリレーを追加';

  @override
  String get addRelaySheetHint => 'wss://relay.example.com';

  @override
  String get addRelaySheetPasteTooltip => 'クリップボードから貼り付け';

  @override
  String get addRelaySheetErrorEmpty => 'リレーのアドレスを入力してください。';

  @override
  String get addRelaySheetErrorInsecureScheme =>
      'このリレーへの通信が暗号化されるよう、wss:// を使用してください。';

  @override
  String get addRelaySheetErrorHasCredentials => 'リレーのURLに認証情報を含めることはできません。';

  @override
  String get addRelaySheetErrorInvalidFormat =>
      'wss://relay.example.com のようなリレーのアドレスを入力してください。';

  @override
  String get avatarSemanticsLabel => 'ユーザーのアバター';

  @override
  String avatarSemanticsFor(String initials) {
    return '$initials さんの';
  }

  @override
  String get avatarSemanticsOnline => 'オンライン';

  @override
  String get avatarSemanticsOffline => 'オフライン';
}
