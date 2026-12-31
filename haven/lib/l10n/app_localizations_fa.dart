// ignore: unused_import
import 'package:intl/intl.dart' as intl;
import 'app_localizations.dart';

// ignore_for_file: type=lint

/// The translations for Persian (`fa`).
class AppLocalizationsFa extends AppLocalizations {
  AppLocalizationsFa([String locale = 'fa']) : super(locale);

  @override
  String get appearanceTitle => 'ظاهر';

  @override
  String get appearanceThemeHeader => 'تم';

  @override
  String get appearanceThemeSystem => 'پیش‌فرض سیستم';

  @override
  String get appearanceThemeSystemSubtitle => 'هماهنگ با تنظیمات دستگاهت';

  @override
  String get appearanceThemeLight => 'روشن';

  @override
  String get appearanceThemeLightSubtitle => 'همیشه از تم روشن استفاده کن';

  @override
  String get appearanceThemeDark => 'تیره';

  @override
  String get appearanceThemeDarkSubtitle => 'همیشه از تم تیره استفاده کن';

  @override
  String get appearanceLanguageTitle => 'زبان';

  @override
  String get languageSystemDefault => 'پیش‌فرض سیستم';

  @override
  String get commonTryAgain => 'تلاش دوباره';

  @override
  String get commonDismiss => 'بستن';

  @override
  String get commonSettings => 'تنظیمات';

  @override
  String get commonInvitations => 'دعوت‌ها';

  @override
  String commonPendingInvitations(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString دعوت در انتظار',
      one: '$countString دعوت در انتظار',
    );
    return '$_temp0';
  }

  @override
  String get commonBack => 'بازگشت';

  @override
  String get commonContinue => 'ادامه';

  @override
  String get commonSkip => 'رد کردن';

  @override
  String get commonRetry => 'تلاش دوباره';

  @override
  String onboardingStepOf(int current, int total) {
    final intl.NumberFormat currentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String currentString = currentNumberFormat.format(current);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'مرحلهٔ $currentString از $totalString';
  }

  @override
  String get onboardingAppName => 'Haven';

  @override
  String get onboardingWelcomeHeadline =>
      'اشتراک موقعیت مکانی خصوصی و مقاوم در برابر سانسور.';

  @override
  String get onboardingWelcomeCta => 'شروع کن';

  @override
  String get onboardingValueProp1Title =>
      'فقط حلقه‌هایت می‌توانند تو را ببینند';

  @override
  String get onboardingValueProp2Title => 'هیچ‌کس نمی‌تواند آن را خاموش کند';

  @override
  String get onboardingValueProp3Title => 'نیازی به حساب کاربری نیست';

  @override
  String get onboardingValueProp1Summary =>
      'روی دستگاهت رمزگذاری می‌شود؛ فقط حلقه‌هایی که انتخاب می‌کنی می‌توانند آن را ببینند. حتی رله‌هایی که آن را منتقل می‌کنند هم نمی‌توانند بخوانندش.';

  @override
  String get onboardingValueProp2Summary =>
      'بدون سرور مرکزی. روی رله‌های مستقل اجرا می‌شود. افراد زیادی آن‌ها را راه‌اندازی می‌کنند، پس هیچ شرکتی نمی‌تواند آن را خاموش کند.';

  @override
  String get onboardingValueProp3Summary =>
      'بدون ایمیل، تلفن یا ثبت‌نام. کلید خصوصی‌ات هرگز از گوشی‌ات بیرون نمی‌رود. نام ناشناسی را که Haven انتخاب می‌کند نگه دار، یا نام خودت را بگذار.';

  @override
  String get onboardingCreateIdentityTitle => 'هویتت را بساز';

  @override
  String get onboardingCreateIdentityCta => 'هویتم را بساز';

  @override
  String get onboardingCreateIdentityLoading => 'در حال آماده‌سازی…';

  @override
  String get onboardingFinishingSetup => 'در حال تکمیل راه‌اندازی…';

  @override
  String get onboardingFinishSetupError =>
      'نتوانستیم راه‌اندازی حسابت را کامل کنیم. اتصالت را بررسی کن و دوباره تلاش کن.';

  @override
  String get onboardingFinishSetupClockError =>
      'نتوانستیم راه‌اندازی حسابت را کامل کنیم، چون رله‌ها زمان این گوشی را نمی‌پذیرند. در تنظیمات سیستم تنظیم خودکار تاریخ و ساعت را روشن کن و بعد دوباره تلاش کن.';

  @override
  String get onboardingCreateIdentityImportPrompt => 'از قبل کلید داری؟';

  @override
  String get onboardingCreateIdentityImportLink => 'به‌جایش آن را وارد کن';

  @override
  String get onboardingCreateIdentityError =>
      'هنگام ساختن هویت مشکلی پیش آمد. لطفاً دوباره تلاش کن.';

  @override
  String get onboardingImportTitle => 'کلید موجودت را وارد کن';

  @override
  String get onboardingImportBody =>
      'کلید خصوصی‌ای را که از یک برنامهٔ سازگار با Haven پشتیبان گرفته‌ای، اینجا جای‌گذاری کن.';

  @override
  String get onboardingImportHint => 'nsec1…';

  @override
  String get onboardingImportCta => 'وارد کردن';

  @override
  String get onboardingImportLoading => 'در حال وارد کردن…';

  @override
  String get onboardingImportInvalid =>
      'این به یک کلید خصوصی معتبر شبیه نیست. لطفاً بررسی کن و دوباره تلاش کن.';

  @override
  String get onboardingImportError =>
      'نتوانستیم آن کلید را وارد کنیم. لطفاً بررسی کن و دوباره تلاش کن.';

  @override
  String get onboardingDisplayNameHint => 'مثلاً علی';

  @override
  String get onboardingDisplayNameError =>
      'نتوانستیم آن نام را ذخیره کنیم. لطفاً دوباره تلاش کن.';

  @override
  String get onboardingPhotoNotSaved =>
      'عکست ذخیره نشد. بعداً می‌توانی آن را در «تنظیمات»، بخش «هویت»، اضافه کنی.';

  @override
  String get onboardingAddPhotoOptional => 'افزودن عکس (اختیاری)';

  @override
  String get commonCancel => 'لغو';

  @override
  String get commonOpenSettings => 'باز کردن تنظیمات';

  @override
  String get settingsTitle => 'تنظیمات';

  @override
  String get settingsIdentityTitle => 'هویت';

  @override
  String get settingsRelaysTitle => 'رله‌ها';

  @override
  String get settingsLocationTitle => 'موقعیت مکانی';

  @override
  String get settingsLocationSubtitleOn => 'اشتراک‌گذاری در پس‌زمینه روشن است';

  @override
  String get settingsLocationSubtitleOff => 'فقط تا وقتی Haven باز است';

  @override
  String get settingsMapStyleTitle => 'سبک نقشه';

  @override
  String get settingsAboutTitle => 'درباره';

  @override
  String get diagnosticReportTitle => 'گزارش عیب‌یابی';

  @override
  String get diagnosticReportIntro =>
      'خلاصه‌ای کوتاه از اینکه اشتراک‌گذاری، دعوت‌ها و رله‌ها روی این دستگاه چطور کار می‌کنند، تا آن را به گزارش اشکال اضافه کنی. خود گزارش به انگلیسی است تا تیم Haven بتواند آن را بخواند.';

  @override
  String get diagnosticReportPrivacy =>
      'این گزارش هیچ نام، موقعیت مکانی، کلید یا نشانی رله‌ای در خود ندارد. Haven هرگز آن را به جایی نمی‌فرستد — خودت انتخاب می‌کنی چه کسی آن را ببیند.';

  @override
  String get diagnosticReportBuilding => 'در حال آماده‌سازی گزارش';

  @override
  String get diagnosticReportCopy => 'کپی گزارش';

  @override
  String get diagnosticReportCopied => 'گزارش کپی شد';

  @override
  String get settingsDebugOverlayTitle => 'روپوش گزارش اشکال‌زدایی';

  @override
  String get settingsDebugOverlaySubtitle => 'نمایش خروجی گزارش روی صفحه';

  @override
  String get relaySettingsTitle => 'رله‌ها';

  @override
  String get relaySettingsNoIdentityTitle => 'بدون هویت';

  @override
  String get relaySettingsNoIdentityMessage =>
      'برای مدیریت رله‌ها، ابتدا یک هویت بساز.';

  @override
  String get relaySettingsLoadIdentityError => 'بارگذاری هویت ناموفق بود.';

  @override
  String get relaySettingsInboxTitle => 'رله‌های صندوق ورودی من';

  @override
  String get relaySettingsKeyPackageTitle => 'رله‌های KeyPackage من';

  @override
  String get relaySettingsProfileTitle => 'رله‌های نمایهٔ من';

  @override
  String get relaySettingsProfileUnderflowTitle =>
      'جست‌وجوی نمایه‌ها موقتاً متوقف شد';

  @override
  String get relaySettingsProfileUnderflowMessage =>
      'تعداد رله‌های نمایه بسیار کم شده است، بنابراین نام و عکس اعضا دیگر به‌روز نمی‌شوند.';

  @override
  String get relaySettingsProfileUnderflowRestoreButton =>
      'بازگرداندن رله‌های پیش‌فرض نمایه';

  @override
  String get relaySettingsLoadRelaysError => 'بارگذاری رله‌ها ناموفق بود.';

  @override
  String get relaySettingsAddRelay => 'افزودن رله';

  @override
  String get relaySettingsRestoreDefaults => 'بازگرداندن پیش‌فرض‌ها';

  @override
  String get relaySettingsAddRelayError => 'افزودن رله ناموفق بود.';

  @override
  String get relaySettingsRemoveRelayError => 'حذف رله ناموفق بود.';

  @override
  String get relaySettingsRestoreTitle => 'رله‌های پیش‌فرض بازگردانده شوند؟';

  @override
  String relaySettingsRestoreBody(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '$countString رلهٔ کنونی تو با پیش‌فرض‌های Haven جایگزین می‌شوند. این کار قابل بازگشت نیست.',
      one:
          '$countString رلهٔ کنونی تو با پیش‌فرض‌های Haven جایگزین می‌شود. این کار قابل بازگشت نیست.',
    );
    return '$_temp0';
  }

  @override
  String get relaySettingsRestoreConfirm => 'بازگرداندن';

  @override
  String get relaySettingsRestoreSuccess => 'پیش‌فرض‌ها بازگردانده شدند.';

  @override
  String get relaySettingsRestoreError => 'بازگرداندن پیش‌فرض‌ها ناموفق بود.';

  @override
  String relaySettingsRemoveTooltip(String url) {
    return 'حذف $url';
  }

  @override
  String get relaySettingsStatusChecking => 'در حال بررسی';

  @override
  String relaySettingsKindLine(String kind, String status) {
    return '$kind: $status';
  }

  @override
  String get relaySettingsKindKeyPackage => 'KeyPackage';

  @override
  String get relaySettingsKindRelayList => 'فهرست رله‌ها';

  @override
  String get relaySettingsKindInboxList => 'فهرست صندوق ورودی';

  @override
  String get relaySettingsPresencePublished => 'منتشر شده';

  @override
  String get relaySettingsPresenceMissing => 'موجود نیست';

  @override
  String get relaySettingsPresenceOutdated => 'نسخهٔ قدیمی';

  @override
  String get relaySettingsLookupTitle => 'رله‌های جست‌وجو';

  @override
  String get relaySettingsPublishingHeld =>
      'تا وقتی از اطلاعیهٔ تنظیمات رله‌ها نگذری و ادامه ندهی، Haven تنظیمات رله‌ها و کلید دعوتت را منتشر نمی‌کند';

  @override
  String get relaySettingsStatusNotChecked => 'بررسی نشده';

  @override
  String get relaySettingsPresencePublishing => 'در حال انتشار…';

  @override
  String get relaySettingsPresenceRefused => 'رله نپذیرفت';

  @override
  String get relaySettingsPresenceUnconfirmed => 'رله تأیید نکرد';

  @override
  String get relaySettingsPresenceNoAnswer => 'بررسی ممکن نشد';

  @override
  String get relaySettingsPresenceHeld => 'موقتاً متوقف';

  @override
  String relaySettingsInfoTooltip(String section) {
    return 'دربارهٔ $section';
  }

  @override
  String get relaySettingsInboxInfoWhat =>
      'وقتی کسی تو را به حلقه‌ای دعوت می‌کند، دعوت به این رله‌ها تحویل داده می‌شود. رله‌ها سرورهای مستقلی هستند که پیام‌ها را دست‌به‌دست می‌کنند. Haven این رله‌ها را برای یافتن دعوت‌های تازه بررسی می‌کند.';

  @override
  String get relaySettingsInboxInfoKeeps =>
      'Haven فهرست صندوق ورودی‌ات را اینجا نگه می‌دارد. این فهرست یادداشت عمومی کوتاهی است که می‌گوید کدام رله‌ها صندوق ورودی تو هستند، تا دیگران بدانند دعوت‌ها را کجا بفرستند. یک نسخه از آن به رله‌های جست‌وجو در پایین همین صفحه هم فرستاده می‌شود. دعوت‌ها طوری مهروموم می‌شوند که فقط خودت بتوانی بازشان کنی.';

  @override
  String get relaySettingsInboxInfoMissing =>
      'کسانی که از Haven استفاده می‌کنند، در رله‌های جست‌وجو دنبال فهرست صندوق ورودی‌ات می‌گردند و برنامه‌های دیگر ممکن است در رله‌های خودت دنبالش بگردند؛ برای همین Haven یک نسخه از آن را روی هر دو نگه می‌دارد. هر ردیف نشان می‌دهد که آیا آن رله نسخهٔ کنونی را دارد یا نه.';

  @override
  String get relaySettingsInboxInfoActions =>
      'می‌توانی رله‌هایی را که به آن‌ها اعتماد داری اضافه کنی و رله‌هایی را که دیگر نمی‌خواهی حذف کنی. Haven اجازه نمی‌دهد آخرین رلهٔ این فهرست را حذف کنی. همهٔ رله‌های این فهرست عمومی‌اند: هر کسی می‌تواند آن‌ها را در فهرست صندوق ورودی‌ات ببیند. وقتی رله‌ای را حذف می‌کنی، Haven از آن می‌خواهد فهرست قدیمی‌ات را پاک کند.';

  @override
  String get relaySettingsInboxInfoTechnical =>
      'برای علاقه‌مندان به جزئیات فنی: فهرست صندوق ورودی‌ات یک رویداد Nostr با kind 10050 است و دعوت‌ها به‌شکل رویدادهای gift wrap با kind 1059 می‌رسند.';

  @override
  String get relaySettingsKeyPackageInfoWhat =>
      'کسی که تو را دعوت می‌کند، برای افزودنت به حلقه به کلید دعوتت نیاز دارد که KeyPackage نام دارد. Haven آن را روی این رله‌ها نگه می‌دارد تا دیگران حتی وقتی گوشی‌ات خاموش است هم بتوانند دعوتت کنند.';

  @override
  String get relaySettingsKeyPackageInfoKeeps =>
      'Haven دو چیز را اینجا نگه می‌دارد: KeyPackage تو، و فهرست رله‌هایت، یعنی یادداشت عمومی کوتاهی که می‌گوید کدام رله‌ها KeyPackage تو را نگه می‌دارند. یک نسخه از فهرست رله‌ها به رله‌های جست‌وجو هم فرستاده می‌شود. KeyPackage تو فقط به رله‌های همین فهرست فرستاده می‌شود. Haven پس از استفاده‌شدن آن، یک KeyPackage تازه جایش می‌گذارد و هر از چندی هم آن را نو می‌کند.';

  @override
  String get relaySettingsKeyPackageInfoMissing =>
      'هر ردیف نشان می‌دهد که آیا آن رله نسخهٔ کنونی KeyPackage و فهرست رله‌هایت را دارد یا نه. اگر رله‌ای KeyPackage تو را نداشته باشد، یا KeyPackage قدیمی‌ای را نگه دارد که Haven جایگزینش کرده است، کسانی که آنجا دنبالش می‌گردند ممکن است نتوانند دعوتت کنند.';

  @override
  String get relaySettingsKeyPackageInfoActions =>
      'می‌توانی رله اضافه یا حذف کنی. Haven اجازه نمی‌دهد آخرین رلهٔ این فهرست را حذف کنی. همهٔ رله‌های این فهرست عمومی‌اند: هر کسی می‌تواند آن‌ها را در فهرست رله‌هایت ببیند. وقتی رله‌ای را حذف می‌کنی، Haven از آن می‌خواهد نسخهٔ قدیمی فهرست رله‌هایت را پاک کند.';

  @override
  String get relaySettingsKeyPackageInfoTechnical =>
      'برای علاقه‌مندان به جزئیات فنی: KeyPackage یک رویداد Marmot با kind 30443 است و فهرست رله‌ها یک رویداد NIP-65 با kind 10002 است.';

  @override
  String get relaySettingsProfileInfoWhat =>
      'وقتی نام یا عکسی ذخیره می‌کنی، Haven نمایهٔ عمومی‌ات را به این رله‌ها می‌فرستد. Haven نام و عکس اعضای دیگر را هم در همین رله‌ها جست‌وجو می‌کند.';

  @override
  String get relaySettingsProfileInfoKeeps =>
      'هر کسی می‌تواند نمایه‌ات را در این رله‌ها جست‌وجو کند. خود عکست روی یک سرور عکس جداگانه ذخیره می‌شود و نمایه‌ات نشانی وب آن را در خود دارد.';

  @override
  String get relaySettingsProfileInfoPrivacy =>
      'Haven نمایه‌ات را فقط به این رله‌ها می‌فرستد و آن‌ها را از رله‌هایی که دعوت‌هایت را حمل می‌کنند جدا نگه می‌دارد. چون نمایه‌ات عمومی است، برنامه‌های دیگر می‌توانند آن را جای دیگری کپی کنند. Haven این فهرست را روی گوشی‌ات نگه می‌دارد و هرگز منتشرش نمی‌کند. رله‌ای در اینجا که بقیهٔ ترافیک تو در Haven را هم حمل می‌کند، با یک هشدار مشخص شده است.';

  @override
  String get relaySettingsProfileInfoActions =>
      'می‌توانی رله اضافه کنی. رله‌های نمایه‌ای را که در خود Haven گنجانده شده‌اند نمی‌توان حذف کرد، چون Haven همیشه دوباره اضافه‌شان می‌کند. این بخش برای هر رله نمادی نشان نمی‌دهد؛ صفحهٔ «هویت» نمایه‌ای را که ذخیره کرده‌ای نشان می‌دهد.';

  @override
  String get relaySettingsProfileInfoTechnical =>
      'برای علاقه‌مندان به جزئیات فنی: نمایه‌ات یک رویداد Nostr با kind 0 است و عکس روی یک سرور Blossom ذخیره می‌شود.';

  @override
  String get relaySettingsLookupInfoWhat =>
      'رله‌های جست‌وجو رله‌های عمومی شناخته‌شده‌ای هستند که برنامه‌ها، وقتی فقط حساب کسی را می‌شناسند، در آن‌ها دنبال رله‌های او می‌گردند. Haven آن‌ها را انتخاب کرده است و برای همهٔ کسانی که از Haven استفاده می‌کنند یکسان‌اند. Haven برای پیدا کردن کسانی که دعوتشان می‌کنی هم از آن‌ها استفاده می‌کند.';

  @override
  String get relaySettingsLookupInfoKeeps =>
      'برای اینکه کسی که فقط حساب تو را می‌شناسد هم بتواند دعوتت کند، Haven فهرست صندوق ورودی و فهرست رله‌هایت را بدون تغییر اینجا کپی می‌کند. اگر در این فهرست‌ها نام یک رلهٔ خصوصی آمده باشد، آن نام اینجا هم دیده می‌شود. Haven در این نقش فقط همین دو فهرست را اینجا کپی می‌کند. برخی از رله‌های جست‌وجو، رله‌های پیش‌فرض Haven برای صندوق ورودی و KeyPackage هم هستند؛ تا وقتی در فهرست‌های تو باشند، آنچه را آن بخش‌ها توضیح می‌دهند هم نگه می‌دارند.';

  @override
  String get relaySettingsLookupInfoMissing =>
      'هر ردیف نشان می‌دهد که آیا آن رله نسخهٔ کنونی هر دو فهرست را دارد یا نه. اگر یک رلهٔ جست‌وجو آن‌ها را نداشته باشد یا نسخه‌های قدیمی‌شان را داشته باشد، کسانی که آنجا جست‌وجو می‌کنند ممکن است تو را پیدا نکنند. یک رله می‌تواند در بیش از یک بخش دیده شود؛ هر بخش فقط چیزی را نشان می‌دهد که آن نقش لازم دارد.';

  @override
  String get relaySettingsLookupInfoActions =>
      'این فهرست در خود Haven گنجانده شده است، پس نمی‌توانی اینجا تغییرش دهی. فهرست‌های صندوق ورودی و KeyPackage در بالا در اختیار خودت هستند.';

  @override
  String get relaySettingsLookupInfoTechnical =>
      'برای علاقه‌مندان به جزئیات فنی: Haven رویدادهای kind 10050 و kind 10002 تو را روی این رله‌ها کپی می‌کند؛ kind 30443 فقط به رله‌های KeyPackage تو می‌رود.';

  @override
  String get relaySettingsLegendTitle => 'معنای نمادها';

  @override
  String get relaySettingsLegendCurrent =>
      'منتشر شده: این رله نسخهٔ کنونی را دارد.';

  @override
  String get relaySettingsLegendPublishing =>
      'در حال انتشار: Haven آن را فرستاده و منتظر است رله تأییدش کند.';

  @override
  String get relaySettingsLegendChecking =>
      'در حال بررسی، یا هنوز بررسی نشده: Haven دارد از رله می‌پرسد چه چیزهایی دارد، یا هنوز از آن نپرسیده است.';

  @override
  String get relaySettingsLegendNotOnRelay =>
      'هنوز روی این رله نیست: یا موجود نیست، یا نسخهٔ قدیمی است، یا رله آن را نپذیرفت، یا رله تأییدش نکرد. برای اینکه ببینی کدام است، روی نماد ضربه بزن. Haven هر بار که اجرا می‌شود، بررسی می‌کند. تا وقتی باز است هم تقریباً هر ۱۰ دقیقه یک بار KeyPackage تو و تقریباً هر ۳۰ دقیقه یک بار فهرست‌هایت را بررسی می‌کند. اگر رله هنوز به آن نیاز داشته باشد، Haven آن را دوباره می‌فرستد. اگر رله‌ای KeyPackage تو را نپذیرفته یا تأیید نکرده باشد، ممکن است Haven پیش از فرستادن دوبارهٔ آن بیشتر صبر کند. اگر Haven مجاز باشد اشتراک‌گذاری را خودبه‌خود دوباره شروع کند، می‌تواند KeyPackage تو را در پس‌زمینه هم بفرستد. اگر یکی از رله‌هایت مدام این را نشان می‌دهد، می‌توانی آن را با رلهٔ دیگری عوض کنی.';

  @override
  String get relaySettingsLegendKeyPackageClock =>
      'اگر هنگام ساخته شدن KeyPackage تو ساعت این گوشی جلو بوده باشد، ممکن است دیگران در آغاز نتوانند دعوتت کنند، حتی جایی که KeyPackage تو با وضعیت منتشر شده نشان داده می‌شود. ممکن است لازم باشد صبر کنند تا زمان واقعی به زمانی برسد که این گوشی آن موقع نشان می‌داد.';

  @override
  String get relaySettingsLegendNoAnswer =>
      'بررسی ممکن نشد: رله پاسخ نداد، شاید چون آفلاین هستی یا رله از کار افتاده است. Haven در بررسی بعدی‌اش دوباره می‌پرسد.';

  @override
  String get relaySettingsLegendHeld =>
      'موقتاً متوقف: Haven فعلاً این را منتشر نمی‌کند. یادداشتی در همین صفحه دلیلش را می‌گوید.';

  @override
  String get relaySettingsHeldNoRelays =>
      'Haven برای فهرستی از فهرست‌های بالا که هیچ رله‌ای ندارد، جایی برای انتشار ندارد. در هر فهرست خالی «بازگرداندن پیش‌فرض‌ها» را بزن تا دوباره منتشر شود.';

  @override
  String get relaySettingsHeldNotYetPublished =>
      'Haven هنوز یکی از فهرست‌های رله‌ات را منتشر نکرده است. این کار را در بررسی بعدی‌اش انجام می‌دهد.';

  @override
  String relaySettingsCheckSettled(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'بررسی رله‌ها تمام شد. به‌روز بودن $count رله تأیید نشده است.',
      one: 'بررسی رله‌ها تمام شد. به‌روز بودن یک رله تأیید نشده است.',
      zero: 'بررسی رله‌ها تمام شد. همه‌چیز به‌روز است.',
    );
    return '$_temp0';
  }

  @override
  String relaySettingsAddedRelayUpToDate(String relay) {
    return 'رلهٔ $relay به‌روز است.';
  }

  @override
  String relaySettingsAddedRelayNotUpToDate(String relay) {
    return 'به‌روز بودن رلهٔ $relay تأیید نشده است. ردیف آن دلیلش را نشان می‌دهد.';
  }

  @override
  String get relaySettingsEmptyTitle => 'هیچ رله‌ای تنظیم نشده';

  @override
  String get relaySettingsEmptyMessage =>
      'برای اینکه دیگران بتوانند به تو دسترسی داشته باشند، به دست‌کم یک رله نیاز داری. برای بازگرداندن پیش‌فرض‌های Haven، روی دکمهٔ پایین بزن.';

  @override
  String get relaySettingsProfileContaminationTooltip =>
      'بقیهٔ ترافیک تو در Haven را هم حمل می‌کند';

  @override
  String relaySettingsProfileContaminationSemantics(String url) {
    return 'هشدار: $url بقیهٔ ترافیک تو در Haven را هم حمل می‌کند؛ پس این رله می‌تواند نمایه‌ات را به همان ترافیک گره بزند';
  }

  @override
  String get relaySettingsInboxRefused =>
      'این رله اجازه نداد Haven دعوت‌هایت را بخواند. آن را حذف کن یا رلهٔ دیگری اضافه کن.';

  @override
  String get relaySettingsInboxRefusedTooltip =>
      'اجازهٔ خواندن دعوت‌ها را به Haven نداد';

  @override
  String relaySettingsInboxRefusedSemantics(String url) {
    return 'هشدار: $url اجازه نداد Haven دعوت‌هایت را بخواند';
  }

  @override
  String get relaySettingsInboxAllRefusedTitle =>
      'هیچ‌کدام از رله‌های صندوق ورودی‌ات اجازه نداد Haven دعوت‌هایت را بخواند';

  @override
  String get relaySettingsInboxAllRefusedMessage =>
      'تا وقتی یکی از رله‌های صندوق ورودی‌ات اجازه ندهد Haven دعوت‌هایت را بخواند، دعوت‌هایی که برایت فرستاده می‌شوند به دستت نمی‌رسند. پیش‌فرض‌ها را بازگردان یا رلهٔ دیگری اضافه کن.';

  @override
  String get locationSettingsTitle => 'موقعیت مکانی';

  @override
  String get locationSettingsDisabledSnack =>
      'اشتراک‌گذاری در پس‌زمینه غیرفعال شد';

  @override
  String get locationSettingsEnabledSnack => 'اشتراک‌گذاری در پس‌زمینه فعال شد';

  @override
  String get locationSettingsNotificationDeniedSnack =>
      'اشتراک‌گذاری در پس‌زمینه به یک اعلان نیاز دارد تا اندروید آن را فعال نگه دارد. فعلاً خاموش است. برای فعال کردنش، اعلان‌های Haven را مجاز کن.';

  @override
  String get locationSettingsBatteryOptSnack =>
      'روشن است. بهینه‌سازی باتری ممکن است روی برخی گوشی‌ها اشتراک‌گذاری را متوقف کند. برای اینکه قابل‌اعتماد بماند، Haven را از بهینه‌سازی باتری مستثنا کن.';

  @override
  String get locationSettingsBatteryOptNote =>
      'بهینه‌سازی باتری برای Haven هنوز روشن است. برخی گوشی‌ها با همین قابلیت، اشتراک‌گذاری در پس‌زمینه را بدون هشدار متوقف می‌کنند. Haven را از آن مستثنا کن تا اشتراک‌گذاری قابل‌اعتماد بماند.';

  @override
  String get locationSettingsAndroidBackgroundRestrictedNote =>
      'اندروید مصرف باتری Haven را در پس‌زمینه محدود کرده است، برای همین ممکن است اشتراک‌گذاری متوقف شود و خودبه‌خود دوباره شروع نشود. می‌توانی این را در تنظیمات برنامهٔ Haven، در بخش «باتری» تغییر بدهی.';

  @override
  String get locationSettingsIosBackgroundRefreshNote =>
      '«به‌روزرسانی برنامه در پس‌زمینه» (Background App Refresh) برای Haven خاموش است، برای همین ممکن است iOS پس از بسته شدن Haven، آن را دوباره در پس‌زمینه اجرا نکند.';

  @override
  String get locationSettingsIosLowPowerNote =>
      '«حالت کم‌مصرف» (Low Power Mode) روشن است. این حالت «به‌روزرسانی برنامه در پس‌زمینه» را موقتاً متوقف می‌کند، برای همین ممکن است iOS تا وقتی حالت کم‌مصرف خاموش نشده، Haven را دوباره در پس‌زمینه اجرا نکند.';

  @override
  String get locationSettingsErrorSnack => 'مشکلی پیش آمد';

  @override
  String get locationSettingsIntro =>
      'هر وقت برنامه باز باشد، Haven موقعیت مکانی‌ات را با حلقه‌هایت به اشتراک می‌گذارد. این را روشن کن تا حلقه‌هایت وقتی Haven در پس‌زمینه است هم آن را ببینند. کنار زدن Haven از فهرست برنامه‌های باز این تنظیم را خاموش نمی‌کند؛ فقط کلید روشن/خاموش زیر این کار را می‌کند.';

  @override
  String get locationSettingsIntroAndroid =>
      'وقتی Haven را از فهرست برنامه‌های باز کنار می‌زنی، اشتراک‌گذاری ادامه پیدا می‌کند. پس از اینکه گوشی‌ات به‌طور عادی دوباره راه‌اندازی شد یا Haven به‌روزرسانی شد، اگر Haven همیشه مجاز به استفاده از موقعیت مکانی‌ات باشد (در اندروید ۱۰ یا قدیمی‌تر، اگر اصلاً مجاز به استفاده از موقعیت مکانی‌ات باشد)، اشتراک‌گذاری خودبه‌خود دوباره شروع می‌شود. اگر این‌طور نباشد، یا اگر گوشی‌ات ناگهان خاموش شده یا کرش کرده باشد، اشتراک‌گذاری متوقف می‌ماند و Haven اعلانی نشان می‌دهد که می‌توانی روی آن ضربه بزنی تا اشتراک‌گذاری از سر گرفته شود. Haven این اعلان را برای هر دلیل فقط یک بار نشان می‌دهد، نه هر بار. اگر از دکمهٔ «متوقف کردن» یا «توقف اجباری» خود اندروید برای Haven استفاده کنی، اشتراک‌گذاری تا وقتی Haven را باز کنی متوقف می‌ماند.';

  @override
  String get locationSettingsIntroAndroidNoUpdateResume =>
      'وقتی Haven را از فهرست برنامه‌های باز کنار می‌زنی، اشتراک‌گذاری ادامه پیدا می‌کند. پس از اینکه گوشی‌ات به‌طور عادی دوباره راه‌اندازی شد، اگر Haven همیشه مجاز به استفاده از موقعیت مکانی‌ات باشد، اشتراک‌گذاری خودبه‌خود دوباره شروع می‌شود. اگر این‌طور نباشد، یا اگر Haven به‌روزرسانی شده باشد، یا اگر گوشی‌ات ناگهان خاموش شده یا کرش کرده باشد، اشتراک‌گذاری متوقف می‌ماند و Haven اعلانی نشان می‌دهد که می‌توانی روی آن ضربه بزنی تا اشتراک‌گذاری از سر گرفته شود. Haven این اعلان را برای هر دلیل فقط یک بار نشان می‌دهد، نه هر بار. اگر از دکمهٔ «متوقف کردن» یا «توقف اجباری» خود اندروید برای Haven استفاده کنی، اشتراک‌گذاری تا وقتی Haven را باز کنی متوقف می‌ماند.';

  @override
  String get locationSettingsIntroIos =>
      'وقتی دسترسی به موقعیت مکانی روی «همیشه» باشد، اشتراک‌گذاری می‌تواند پس از بسته شدن Haven خودبه‌خود دوباره شروع شود، حتی اگر جابه‌جا نشده باشی؛ زمانش را iOS تعیین می‌کند، برای همین تضمینی در کار نیست. iOS می‌تواند Haven را پس از آنکه چند صد متر جابه‌جا شده باشی بیدار کند، و همچنین وقتی برنامه‌ها را در پس‌زمینه تازه‌سازی می‌کند. اگر Haven را از فهرست برنامه‌های باز کنار بزنی، اشتراک‌گذاری باز هم می‌تواند خودبه‌خود دوباره شروع شود، اما iOS معمولاً صبر می‌کند تا چند صد متر جابه‌جا شده باشی. پس از راه‌اندازی دوبارهٔ گوشی‌ات، این اتفاق فقط وقتی می‌افتد که قفل آن را هم باز کرده باشی. با «هنگام استفاده از برنامه»، اشتراک‌گذاری با بسته شدن Haven متوقف می‌شود و وقتی دوباره بازش کنی، از سر گرفته می‌شود.';

  @override
  String get locationSettingsToggleTitle => 'اشتراک‌گذاری در پس‌زمینه';

  @override
  String get locationSettingsToggleSubtitle =>
      'تا وقتی Haven در پس‌زمینه است، به اشتراک‌گذاری ادامه بده';

  @override
  String get locationSettingsIosLimitedNote =>
      'اشتراک‌گذاری با همین مجوز فعلی همچنان در پس‌زمینه کار می‌کند و در این مدت iOS نوار آبی موقعیت مکانی را در بالای صفحه نشان می‌دهد. اگر Haven بسته شود، اشتراک‌گذاری تا وقتی دوباره بازش کنی متوقف می‌ماند. اگر در تنظیمات، دسترسی Haven به موقعیت مکانی روی «همیشه» باشد، اشتراک‌گذاری می‌تواند پس از بسته شدن Haven خودبه‌خود دوباره شروع شود، حتی اگر جابه‌جا نشده باشی؛ زمانش را iOS تعیین می‌کند. با «همیشه»، ممکن است iOS به‌جای آن نوار، پیکان موقعیت مکانی را در نوار وضعیت نشان بدهد.';

  @override
  String get locationSettingsResumeConsentNote =>
      'اشتراک‌گذاری در پس‌زمینه روشن است. اگر متوقف شود، مثلاً وقتی گوشی‌ات دوباره راه‌اندازی می‌شود، Haven تا وقتی با اطلاعیهٔ به‌روزشده دربارهٔ اشتراک‌گذاری در پس‌زمینه موافقت نکنی، آن را خودبه‌خود دوباره شروع نمی‌کند.';

  @override
  String get locationSettingsResumeConsentAction => 'بررسی اطلاعیه';

  @override
  String locationSettingsAndroidAllTimeNote(String optionLabel) {
    return 'مجوز موقعیت مکانی Haven روی «$optionLabel» نیست، برای همین پس از راه‌اندازی دوبارهٔ گوشی یا به‌روزرسانی Haven، اشتراک‌گذاری خودبه‌خود دوباره شروع نمی‌شود. در آن صورت، اشتراک‌گذاری تا وقتی Haven را باز کنی متوقف می‌ماند. Haven فقط بار اول با یک اعلان این را به تو یادآوری می‌کند.';
  }

  @override
  String get locationSettingsAndroidAllTimeAction => 'تغییر مجوز';

  @override
  String get locationBackgroundAllTimeOptionFallback => 'همیشه مجاز';

  @override
  String get locationSettingsAndroidHeader =>
      'تنظیمات سیستم‌عامل برای قابلیت اطمینان';

  @override
  String get locationSettingsAndroidNotification =>
      'Haven به یک اعلان ماندگار نیاز دارد تا اندروید سرویس پس‌زمینه را فعال نگه دارد. اگر مجوز اعلان را رد کرده‌ای، تنظیمات را باز کن و اعلان‌های Haven را مجاز کن.';

  @override
  String get locationSettingsAndroidBattery =>
      'برای اشتراک‌گذاری پس‌زمینهٔ قابل‌اعتماد، Haven را از بهینه‌سازی باتری نیز مستثنا کن. برای این کار به تنظیمات ← برنامه‌ها ← Haven ← باتری برو و «نامحدود» را انتخاب کن.';

  @override
  String get locationSettingsAndroidVendors =>
      'روی دستگاه‌های Samsung، ‏Haven را از «Sleeping apps» حذف کن (Device care ← Battery ← Background usage limits). روی Xiaomi، ‏Autostart را برای Haven فعال کن.';

  @override
  String get locationSettingsIosGuidance =>
      'تا وقتی اشتراک‌گذاری در پس‌زمینه روشن است، Haven یک نشست موقعیت مکانی را فعال نگه می‌دارد تا حلقه‌هایت همچنان تو را ببینند.';

  @override
  String get locationSettingsIosIndicatorArrow =>
      'iOS تا وقتی Haven از موقعیت مکانی‌ات استفاده می‌کند، خودش پیکان موقعیت مکانی را در نوار وضعیت نشان می‌دهد و تا مدتی پس از آن هم همان پیکان را در «Location Services» کنار Haven نگه می‌دارد.';

  @override
  String get locationSettingsIosIndicatorBar =>
      'با مجوز «همیشه» که داده‌ای، تا وقتی Haven از موقعیت مکانی‌ات استفاده می‌کند، iOS خودش نوار آبی موقعیت مکانی را در بالای صفحه نشان می‌دهد.';

  @override
  String get locationDisclosureTitle => 'اشتراک‌گذاری موقعیت مکانی‌ات';

  @override
  String get locationDisclosureWhy =>
      'Haven موقعیت مکانی لحظه‌ای تو را به افراد حلقه‌هایی که انتخاب می‌کنی نشان می‌دهد و موقعیت آن‌ها را روی نقشه به تو نشان می‌دهد. برای این کار، Haven به اجازهٔ استفاده از موقعیت مکانی دقیق دستگاهت نیاز دارد.';

  @override
  String get locationDisclosureHow =>
      'موقعیت مکانی‌ات روی دستگاه خودت به‌صورت سرتاسری رمزگذاری می‌شود؛ برای همین فقط اعضای حلقه‌هایی که انتخاب می‌کنی می‌توانند آن را بخوانند، نه Haven. ‏Haven هیچ سروری از خودش ندارد: به‌روزرسانی‌های رمزگذاری‌شده‌ات از رله‌های مستقلی می‌گذرند که آدم‌های دیگری آن‌ها را اداره می‌کنند؛ این رله‌ها نشانی شبکه‌ات را می‌بینند، اما هرگز نمی‌بینند کجایی. برای کشیدن نقشه، محدوده‌های اطراف تو و حلقه‌ات از Stadia Maps خواسته می‌شود؛ پس این سرویس تقریباً می‌فهمد آنجا کجاست، اما هرگز نام تو، کلید تو یا اعضای حلقه‌هایت را نمی‌داند. Stadia Maps می‌گوید اطلاعات شخصی را نمی‌فروشد و مبادله نمی‌کند، هیچ کوکی‌ای روی دستگاهت نمی‌گذارد و گزارش‌های سرورش را حدود دو هفته نگه می‌دارد — این سیاست خودِ آن‌هاست، نه چیزی که Haven بتواند به آن‌ها تحمیل کند.';

  @override
  String get locationDisclosureSharing =>
      'تا وقتی Haven باز است و تو در حلقه‌ای هستی، موقعیت مکانی‌ات هر چند دقیقه یک‌بار خودکار فرستاده می‌شود. هیچ حالت مکثی وجود ندارد. برای توقف اشتراک‌گذاری با یک حلقه، آن حلقه را ترک کن.';

  @override
  String get locationDisclosureBackgroundAndroid =>
      'این برنامه از داده‌های موقعیت مکانی استفاده می‌کند تا اشتراک‌گذاری با حلقه‌هایت را ممکن کند، حتی وقتی برنامه بسته است یا از آن استفاده نمی‌کنی.';

  @override
  String get locationDisclosureBackgroundIos =>
      'این برنامه از داده‌های موقعیت مکانی استفاده می‌کند تا اشتراک‌گذاری با حلقه‌هایت را ممکن کند، حتی وقتی Haven در پس‌زمینه است و تو از آن استفاده نمی‌کنی. اگر دسترسی به موقعیت مکانی روی «همیشه» باشد، پس از بسته شدن Haven، حتی اگر جابه‌جا نشده باشی، اشتراک‌گذاری می‌تواند خودبه‌خود دوباره شروع شود؛ زمانش را iOS تعیین می‌کند، برای همین تضمینی در کار نیست. iOS می‌تواند Haven را پس از آنکه چند صد متر جابه‌جا شده باشی بیدار کند، و همچنین وقتی برنامه‌ها را در پس‌زمینه تازه‌سازی می‌کند. اگر Haven را از فهرست برنامه‌های باز کنار بزنی، اشتراک‌گذاری باز هم می‌تواند خودبه‌خود دوباره شروع شود، اما iOS معمولاً صبر می‌کند تا چند صد متر جابه‌جا شده باشی. پس از راه‌اندازی دوباره، این اتفاق فقط وقتی می‌افتد که قفل گوشی‌ات را هم باز کرده باشی. با «هنگام استفاده از برنامه»، اشتراک‌گذاری با بسته شدن Haven متوقف می‌شود و تا وقتی دوباره بازش کنی متوقف می‌ماند.';

  @override
  String get locationDisclosureManage =>
      'هر وقت خواستی می‌توانی اشتراک‌گذاری در پس‌زمینه را از تنظیمات ← موقعیت مکانی خاموش کنی.';

  @override
  String get locationDisclosureAgree => 'موافقم';

  @override
  String get locationDisclosureNotNow => 'الان نه';

  @override
  String get locationDisclosureUpdateLead =>
      'اشتراک‌گذاری در پس‌زمینه از وقتی آن را روشن کردی تغییر کرده است. حالا Haven می‌تواند در مواردی که پایین‌تر آمده، اشتراک‌گذاری را پس از متوقف شدن خودبه‌خود دوباره شروع کند؛ مثلاً پس از راه‌اندازی دوبارهٔ گوشی‌ات. اگر «الان نه» را انتخاب کنی، اشتراک‌گذاری در پس‌زمینه مثل قبل کار می‌کند، اما وقتی متوقف شد، تا وقتی Haven را باز کنی متوقف می‌ماند.';

  @override
  String locationBackgroundAllTimeStep(String optionLabel) {
    return 'در گام بعد، در صفحه‌ای که اندروید باز می‌کند، مجوز موقعیت مکانی Haven را روی «$optionLabel» بگذار تا اشتراک‌گذاری بتواند پس از راه‌اندازی دوبارهٔ گوشی‌ات، و در اندروید ۱۴ یا جدیدتر پس از به‌روزرسانی Haven، خودبه‌خود دوباره شروع شود. اگر این کار را نکنی، اشتراک‌گذاری تا وقتی گوشی‌ات دوباره راه‌اندازی شود یا Haven به‌روزرسانی شود همچنان کار می‌کند، و بعد از آن تا وقتی Haven را باز کنی متوقف می‌ماند.';
  }

  @override
  String get fgsNotificationSharing =>
      'Haven در حال ارسال و دریافت موقعیت مکانی و به‌روزرسانی‌های حلقه است';

  @override
  String get androidResumeNoticeTitle =>
      'اشتراک‌گذاری موقعیت مکانی متوقف شده است';

  @override
  String get androidResumeNoticeBody =>
      'ضربه بزن تا Haven باز شود و اشتراک‌گذاری موقعیت مکانی‌ات با حلقه‌هایت از سر گرفته شود.';

  @override
  String get androidResumeNoticeChannelName => 'یادآوری‌های اشتراک‌گذاری';

  @override
  String get fgsNotificationPaused =>
      'Haven موقتاً متوقف است — برنامه را باز کن تا اشتراک‌گذاری از سر گرفته شود';

  @override
  String get fgsNotificationOpen => 'Haven باز است';

  @override
  String get fgsChannelName => 'اشتراک‌گذاری موقعیت مکانی';

  @override
  String get fgsChannelDescription =>
      'این اعلان، Haven را فعال نگه می‌دارد تا موقعیت مکانی رمزگذاری‌شده‌ات را در پس‌زمینه به اشتراک بگذارد.';

  @override
  String get mapStyleTitle => 'سبک نقشه';

  @override
  String get mapStyleMinimalTitle => 'ساده';

  @override
  String get mapStyleMinimalSubtitle =>
      'بومی آرام و کم‌جزئیات که از تم روشن یا تیرهٔ تو پیروی می‌کند';

  @override
  String get mapStyleDetailedTitle => 'پرجزئیات';

  @override
  String get mapStyleDetailedSubtitle =>
      'خیابان‌ها، برچسب‌ها و مکان‌ها به‌صورت تمام‌رنگی';

  @override
  String get mapStyleOutdoorsTitle => 'طبیعت‌گردی';

  @override
  String get mapStyleOutdoorsSubtitle =>
      'زمین سایه‌دار همراه با مسیرها و پارک‌ها';

  @override
  String get mapStylePreviewHeader => 'پیش‌نمایش';

  @override
  String get mapStylePreviewCity => 'شهر';

  @override
  String get mapStylePreviewNature => 'طبیعت';

  @override
  String mapStylePreviewSemantics(String scene, String style) {
    return 'پیش‌نمایش نقشه ($scene): $style';
  }

  @override
  String get aboutTitle => 'درباره';

  @override
  String get aboutHeroName => 'Haven';

  @override
  String get aboutHeroTagline =>
      'اشتراک موقعیت مکانی خصوصی و مقاوم در برابر سانسور.';

  @override
  String get aboutLicensesTitle => 'مجوزهای متن‌باز';

  @override
  String get aboutLicensesLegalese => '© 2026 Haven · MIT License';

  @override
  String get aboutReportMapIssue => 'گزارش مشکل نقشه';

  @override
  String get aboutSupportOsm => 'حمایت از OpenStreetMap';

  @override
  String get aboutMapAttribution =>
      '© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\nMap data licensed under ODbL';

  @override
  String get aboutLinkOpenError => 'نتوانستیم پیوند را باز کنیم';

  @override
  String get aboutFooterLicense => 'تحت مجوز MIT License';

  @override
  String aboutFooterVersion(String version) {
    return 'نسخهٔ $version';
  }

  @override
  String get relaySettingsBackendCaption =>
      'Haven سرور خودش را ندارد. به‌روزرسانی‌های رمزگذاری‌شده‌ات از میان سرورهای مستقلی می‌گذرند که رله نامیده می‌شوند و نمی‌توانند موقعیت مکانی یا پیام‌هایت را بخوانند.';

  @override
  String get commonClearAll => 'پاک کردن همه';

  @override
  String commonMemberCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString عضو',
      one: '$countString عضو',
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
  String get circlesTitle => 'حلقه‌ها';

  @override
  String get circlesRefreshTooltip => 'تازه‌سازی حلقه‌ها';

  @override
  String get circlesRequiresIdentity =>
      'ساختن حلقه ابتدا به تنظیم هویت نیاز دارد';

  @override
  String get circlesCreateCta => 'ساختن حلقه';

  @override
  String get circlesYourCircles => 'حلقه‌های تو';

  @override
  String get circlesEmptyTitle => 'هنوز حلقه‌ای نیست';

  @override
  String get circlesEmptyMessage =>
      'یک حلقه بساز تا اشتراک موقعیت مکانی‌ات با دوستان و خانوادهٔ مورد اعتمادت را آغاز کنی.';

  @override
  String get circlesSheetEmptyMessage =>
      'یک حلقه بساز تا اشتراک موقعیت مکانی‌ات با مخاطبان مورد اعتمادت را آغاز کنی.';

  @override
  String get circlesLoadError => 'نتوانستیم حلقه‌ها را بارگذاری کنیم';

  @override
  String get circlesSelectToView => 'برای دیدن اعضا، یک حلقه انتخاب کن';

  @override
  String get circlesNoMembers => 'این حلقه عضوی ندارد';

  @override
  String get createCircleTitle => 'افزودن اعضا';

  @override
  String createCircleSelectedCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'انتخاب‌شده ($countString)';
  }

  @override
  String get createCircleEmptyTitle => 'افزودن اعضای حلقه';

  @override
  String get createCircleEmptyMessage =>
      'برای افزودن اعضا، با کلید عمومی جست‌وجو کن یا کد QR آن‌ها را اسکن کن.';

  @override
  String get createCircleNoValidMembers => 'عضو معتبری برای دعوت وجود ندارد';

  @override
  String get createCircleNoIdInQr => 'کلید عمومی معتبری در کد QR یافت نشد';

  @override
  String get memberLookupNotFound =>
      'هنوز حسابی در Haven برای این کلید عمومی پیدا نشد. اگر این فرد تازه Haven را راه‌اندازی کرده، یک دقیقهٔ دیگر دوباره تلاش کن.';

  @override
  String get memberLookupIncomplete =>
      'نتوانستیم جست‌وجوی این کلید عمومی را کامل کنیم. اتصالت را بررسی کن و دوباره تلاش کن.';

  @override
  String get createCircleSomethingWentWrong => 'مشکلی پیش آمد';

  @override
  String get nameCircleTitle => 'نام حلقه‌ات را بگذار';

  @override
  String nameCircleMembersToInvite(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString عضو دعوت می‌شوند',
      one: '$countString عضو دعوت می‌شود',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleNameLabel => 'نام حلقه';

  @override
  String get nameCircleNameHint => 'مثلاً خانواده، دوستان نزدیک';

  @override
  String get nameCircleNameEmptyError => 'لطفاً یک نام برای حلقه وارد کن';

  @override
  String get nameCircleNameTooLongError => 'نام باید ۵۰ نویسه یا کمتر باشد';

  @override
  String get nameCircleSharingInfo =>
      'همهٔ افراد این حلقه می‌توانند موقعیت مکانی و نام و عکس عمومی یکدیگر را ببینند. نام و عکس تو روی شبکهٔ Nostr عمومی‌اند، نه خصوصیِ این حلقه. این حلقه از هر حلقهٔ دیگری که در آن هستی جداست، پس اعضایش نمی‌توانند حلقه‌های دیگرت یا اعضای آن‌ها را ببینند.';

  @override
  String get nameCircleCreateCta => 'ساختن حلقه';

  @override
  String get nameCircleStageCreatingGroup => 'در حال ساختن گروه امن...';

  @override
  String get nameCircleStageComplete => 'انجام شد!';

  @override
  String nameCircleProgressSemantics(String stage) {
    return 'پیشرفت ساخت: $stage';
  }

  @override
  String nameCirclePercentComplete(int percent) {
    final intl.NumberFormat percentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String percentString = percentNumberFormat.format(percent);

    return '$percentString درصد انجام شد';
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
          'حلقهٔ «$name» ساخته شد. تاکنون $sentString از $totalString دعوت فرستاده شده است. Haven حداکثر تا چهار روز به فرستادن بقیه ادامه می‌دهد. وقتی Haven باز است این کار را انجام می‌دهد و اگر Haven مجاز باشد اشتراک‌گذاری را خودبه‌خود دوباره شروع کند، در پس‌زمینه هم آن را ادامه می‌دهد. اگر کسی تا پایان این مدت نپیوسته باشد، او را حذف کن و دوباره اضافه کن.',
      one:
          'حلقهٔ «$name» ساخته شد. تاکنون $sentString از $totalString دعوت فرستاده شده است. Haven حداکثر تا چهار روز به فرستادن آن ادامه می‌دهد. وقتی Haven باز است این کار را انجام می‌دهد و اگر Haven مجاز باشد اشتراک‌گذاری را خودبه‌خود دوباره شروع کند، در پس‌زمینه هم آن را ادامه می‌دهد. اگر آن شخص تا پایان این مدت نپیوسته باشد، او را حذف کن و دوباره اضافه کن.',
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
      other: 'حلقهٔ «$name» ساخته شد! $countString دعوت فرستاده شد.',
      one: 'حلقهٔ «$name» ساخته شد! $countString دعوت فرستاده شد.',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleIdentityError =>
      'خطای هویت. لطفاً تنظیمات هویتت را بررسی کن.';

  @override
  String get nameCircleCreateError =>
      'ساختن حلقه ناموفق بود. لطفاً دوباره تلاش کن.';

  @override
  String nameCircleRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'فقط می‌توانی در $limitString حلقه باشی. یکی از حلقه‌هایت را ترک کن تا برای یک حلقهٔ تازه جا باز شود.';
  }

  @override
  String get circleCreateRefusedNoLocationRelay =>
      'Haven نمی‌تواند این حلقه را بسازد: همهٔ رله‌هایی که برای حلقه‌ها به کار می‌برد، در فهرست‌های رلهٔ خودت هستند یا زمانی بوده‌اند، پس به‌روزرسانی‌های این حلقه از هیچ‌کدامشان نمی‌توانند بگذرند.';

  @override
  String get circleCreateRefusedCircleFull =>
      'یک حلقهٔ تازه نمی‌تواند با همهٔ کسانی که انتخاب کردی شروع شود. چیزی فرستاده نشد و هیچ حلقه‌ای ساخته نشد. ممکن است شروع با افراد کمتر کمک کند.';

  @override
  String get circleCreateRefusedCircleFullOne =>
      'یک حلقهٔ تازه نمی‌تواند با این شخص شروع شود. چیزی فرستاده نشد و هیچ حلقه‌ای ساخته نشد.';

  @override
  String addMemberTitle(String circleName) {
    return 'افزودن به $circleName';
  }

  @override
  String get addMemberInfo =>
      'به‌محض اینکه بپذیرد، موقعیت مکانی همه را از آن لحظه به بعد می‌بیند، و هرگز چیزی را که پیش از پیوستنش فرستاده شده نمی‌بیند. کلید عمومی همهٔ کسانی را هم که از پیش در این حلقه‌اند می‌بیند.';

  @override
  String get addMemberAlreadyInCircle => 'از قبل در این حلقه است';

  @override
  String addMemberSendInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'فرستادن دعوت‌ها',
      one: 'فرستادن دعوت',
    );
    return '$_temp0';
  }

  @override
  String addMemberSendingInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'در حال فرستادن دعوت‌ها...',
      one: 'در حال فرستادن دعوت...',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentToCircle(int count, String circleName) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'دعوت‌ها به $circleName فرستاده شدند',
      one: 'دعوت به $circleName فرستاده شد',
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
          'تاکنون $sentString از $totalString دعوت برای پیوستن به $circleName فرستاده شده است. Haven حداکثر تا چهار روز به فرستادن بقیه ادامه می‌دهد. وقتی Haven باز است این کار را انجام می‌دهد و اگر Haven مجاز باشد اشتراک‌گذاری را خودبه‌خود دوباره شروع کند، در پس‌زمینه هم آن را ادامه می‌دهد. اگر کسی تا پایان این مدت نپیوسته باشد، او را حذف کن و دوباره اضافه کن.',
      one:
          'تاکنون $sentString از $totalString دعوت برای پیوستن به $circleName فرستاده شده است. Haven حداکثر تا چهار روز به فرستادن آن ادامه می‌دهد. وقتی Haven باز است این کار را انجام می‌دهد و اگر Haven مجاز باشد اشتراک‌گذاری را خودبه‌خود دوباره شروع کند، در پس‌زمینه هم آن را ادامه می‌دهد. اگر آن شخص تا پایان این مدت نپیوسته باشد، او را حذف کن و دوباره اضافه کن.',
    );
    return '$_temp0';
  }

  @override
  String addMemberReinviteNeeded(String circleName) {
    return 'Haven نمی‌تواند دعوت را برای پیوستن به $circleName بفرستد. آن شخص را حذف کن و دوباره اضافه‌اش کن.';
  }

  @override
  String get memberCannotReceiveInvitations =>
      'Haven نمی‌تواند همهٔ کسانی را که انتخاب کردی دعوت کند، چون نتوانست جایی برای فرستادن دست‌کم یکی از دعوت‌هایشان پیدا کند. از کسانی که انتخاب کردی بخواه بررسی کنند که برنامه‌شان می‌تواند دعوت دریافت کند، بعد دوباره تلاش کن.';

  @override
  String get addMemberCircleFull =>
      'این حلقه برای این شخص جا ندارد، پس هیچ‌کس اضافه نشد.';

  @override
  String get addMemberCircleFullSeveral =>
      'این حلقه نمی‌تواند به همهٔ کسانی که انتخاب کردی جا بدهد، پس هیچ‌کس اضافه نشد. ممکن است افراد کمتری جا شوند.';

  @override
  String get missedInvitationsShowWho => 'نمایش افراد';

  @override
  String missedInvitationsTitle(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'دعوت‌ها فرستاده نشد',
      one: 'دعوت فرستاده نشد',
    );
    return '$_temp0';
  }

  @override
  String get addMemberError => 'افزودن عضو ناموفق بود. لطفاً دوباره تلاش کن.';

  @override
  String get qrScannerTitle => 'اسکن کد QR';

  @override
  String get qrScannerToggleFlash => 'تغییر وضعیت فلش';

  @override
  String get qrScannerSwitchCamera => 'تعویض دوربین';

  @override
  String get qrScannerInstruction => 'کد QR را درون کادر قرار بده';

  @override
  String get qrScannerScanning => 'در حال اسکن...';

  @override
  String get qrScannerCameraDenied =>
      'Haven برای اسکن کد QR به دسترسی به دوربین نیاز دارد. می‌توانی این دسترسی را در تنظیمات بدهی.';

  @override
  String get qrScannerCameraUnavailable => 'در حال حاضر دوربین در دسترس نیست.';

  @override
  String get circleMemberNoRecentLocation => 'موقعیت اخیری وجود ندارد';

  @override
  String get circleMemberRemoveTooltip => 'حذف از حلقه';

  @override
  String circleMemberRemoveDialogTitle(String name) {
    return '$name حذف شود؟';
  }

  @override
  String get circleMemberRemoveDialogBody =>
      'به‌محض اینکه بقیهٔ اعضای حلقه خود را با این تغییر هماهنگ کنند، او دیگر نمی‌تواند چیز تازه‌ای از این حلقه بخواند؛ این کار معمولاً چند دقیقه طول می‌کشد و برای کسی که آن موقع آفلاین بوده بیشتر. آنچه پیش‌تر گرفته روی گوشی‌اش می‌ماند. تنها راه برگرداندنش این است که دوباره دعوتش کنی.';

  @override
  String get circleMemberRemoveConfirm => 'حذف';

  @override
  String circleMemberRemoveInProgress(String name) {
    return 'در حال حذف $name…';
  }

  @override
  String circleMemberRemoveSuccess(String name) {
    return '$name از حلقه حذف شد';
  }

  @override
  String circleMemberRemoveError(String name) {
    return 'نتوانستیم $name را حذف کنیم. چیزی تغییر نکرد؛ اتصالت را بررسی کن و دوباره تلاش کن.';
  }

  @override
  String circleMemberRemoveAwaitingAnnouncement(String name) {
    return 'هنوز در حال حذف $name: در انتظار رله‌ها. تا وقتی این کار تمام نشده، چیزی با این حلقه به اشتراک گذاشته نمی‌شود.';
  }

  @override
  String get circleMemberAdmin => 'مدیر';

  @override
  String get circleMemberHintNoLocation => 'موقعیتی در دسترس نیست';

  @override
  String get circleMemberHintMember => 'عضو';

  @override
  String get circleMemberHintTapToCenter =>
      'برای تمرکز نقشه روی موقعیتشان ضربه بزن';

  @override
  String get pendingMemberRetryTooltip => 'تلاش دوباره برای تأیید';

  @override
  String get pendingMemberRemoveTooltip => 'حذف از فهرست';

  @override
  String get pendingMemberValidating => 'در حال تأیید';

  @override
  String get pendingMemberValid => 'معتبر';

  @override
  String get pendingMemberWarning => 'هشدار';

  @override
  String get pendingMemberCheckingAvailability =>
      'در حال بررسی در دسترس بودن...';

  @override
  String get pendingMemberReadyToInvite => 'آمادهٔ دعوت';

  @override
  String get pendingMemberNeedsUpdate =>
      'باید Haven را به‌روزرسانی کند یا باز کند';

  @override
  String get memberKeyPackageStale =>
      'Haven فعلاً نمی‌تواند این فرد را دعوت کند. از او بخواه Haven را باز کند، بعد دوباره تلاش کن.';

  @override
  String get memberSearchHint => 'کلید عمومی را وارد کن...';

  @override
  String get memberSearchPasteTooltip => 'جای‌گذاری از کلیپ‌بورد';

  @override
  String get memberSearchAddTooltip => 'افزودن عضو';

  @override
  String get memberSearchScanTooltip => 'اسکن کد QR';

  @override
  String get memberSearchHelper =>
      'از مخاطبانت کلید عمومی یا کد QR آن‌ها را بخواه';

  @override
  String get memberSearchNoValidId => 'کلید عمومی معتبری یافت نشد';

  @override
  String get memberSearchAlreadyAdded => 'این عضو از قبل افزوده شده است';

  @override
  String get memberPickerSectionRoster => 'اعضای حلقه‌هایت';

  @override
  String get memberPickerTierRoster => 'عضوِ حلقه‌هایت';

  @override
  String get memberPickerNoMatches => 'در حلقه‌هایت نتیجه‌ای یافت نشد';

  @override
  String get memberPickerLoading => 'در حال خواندن فهرست افرادِ حلقه‌هایت';

  @override
  String get memberPickerDirectoryUnavailable =>
      'فعلاً نتوانستیم فهرست افرادِ حلقه‌هایت را بارگذاری کنیم';

  @override
  String memberPickerMatchesAnnouncement(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'نتایج: $countString';
  }

  @override
  String get memberPickerReasonSelf => 'این کلید عمومی خودت است';

  @override
  String get memberPickerReadPublicKey => 'خواندن کلید عمومی با صدای بلند';

  @override
  String get memberPickerSectionRecent => 'به‌تازگی در حلقه‌هایت';

  @override
  String get memberPickerTierRecent => 'به‌تازگی در حلقه‌هایت';

  @override
  String get memberPickerNicknameNote =>
      'نام مستعاری که خودت برایش گذاشته‌ای، نه نام عمومی‌اش';

  @override
  String memberPickerCollisionCircleLabel(String circleName) {
    return 'حلقه: $circleName';
  }

  @override
  String get memberPickerStrangerLookingUp =>
      'در حال جست‌وجوی نمایهٔ منتشرشده…';

  @override
  String get memberPickerStrangerNotFound => 'نام منتشرشده‌ای یافت نشد';

  @override
  String memberPickerStrangerFoundAnnouncement(String name) {
    return 'نام منتشرشده: $name';
  }

  @override
  String selectedMembersMore(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '‏+$countString مورد دیگر';
  }

  @override
  String get invitationCardHeading => 'دعوت به حلقه';

  @override
  String invitationCardSemantics(String inviter) {
    return 'دعوتی برای پیوستن به یک حلقه، از سوی $inviter';
  }

  @override
  String invitationCardInvitedBySemantics(String inviter) {
    return 'دعوت‌کننده: کلید عمومی $inviter';
  }

  @override
  String invitationCardInvitedBy(String inviter) {
    return 'دعوت‌کننده: $inviter';
  }

  @override
  String get invitationCardNicknameNote =>
      'نام مستعاری که خودت برایش گذاشته‌ای، نه نام عمومی‌اش';

  @override
  String get invitationCardJustNow => 'همین حالا';

  @override
  String invitationCardDaysAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}d پیش';
  }

  @override
  String invitationCardHoursAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}h پیش';
  }

  @override
  String invitationCardMinutesAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}m پیش';
  }

  @override
  String get invitationCardDecline => 'رد کردن';

  @override
  String get invitationCardAccept => 'پذیرفتن';

  @override
  String get invitationAcceptedSnack => 'دعوت پذیرفته شد';

  @override
  String get invitationDeclinedSnack => 'دعوت رد شد';

  @override
  String get invitationAcceptError =>
      'پذیرفتن دعوت ناموفق بود. لطفاً دوباره تلاش کن.';

  @override
  String invitationNeedsNewInviteError(String name) {
    return 'این دعوت دیگر قابل استفاده نیست. از $name بخواه دوباره دعوتت کند. شاید اول لازم باشد Haven را به‌روزرسانی کند.';
  }

  @override
  String get rejoinDialogTitle => 'دوباره به این حلقه می‌پیوندی؟';

  @override
  String rejoinDialogBody(String inviterName, String circleName) {
    return '$inviterName تو را به «$circleName» دعوت کرده، حلقه‌ای که از قبل روی این گوشی هست. این ممکن است وقتی پیش بیاید که از آن حذف شده‌ای و دوباره دعوت شده‌ای. با پیوستن دوباره، نسخهٔ این گوشی از حلقه جایگزین می‌شود. با «رد کردن»، این دعوت برای همیشه پایان می‌یابد؛ با «لغو»، برای بعد می‌ماند.';
  }

  @override
  String rejoinDialogBodyUnnamed(String circleName) {
    return 'به «$circleName» دعوت شده‌ای، حلقه‌ای که از قبل روی این گوشی هست. این ممکن است وقتی پیش بیاید که از آن حذف شده‌ای و دوباره دعوت شده‌ای. با پیوستن دوباره، نسخهٔ این گوشی از حلقه جایگزین می‌شود. با «رد کردن»، این دعوت برای همیشه پایان می‌یابد؛ با «لغو»، برای بعد می‌ماند.';
  }

  @override
  String get rejoinDialogConfirm => 'پیوستن دوباره';

  @override
  String invitationRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'فقط می‌توانی در $limitString حلقه باشی. این دعوت در انتظار می‌ماند؛ یکی از حلقه‌هایت را ترک کن و بعد دعوت را بپذیر.';
  }

  @override
  String get invitationOwnChangeUnresolvedError =>
      'این دعوت را هنوز نمی‌توان پذیرفت. تغییری که این گوشی در حلقه ایجاد کرده، هنوز منتظر تأیید یک رله است. دعوتت نگه داشته شده است. می‌توانی بعداً آن را بپذیری.';

  @override
  String get invitationDeclineError =>
      'رد کردن دعوت ناموفق بود. لطفاً دوباره تلاش کن.';

  @override
  String get circleSelectorLabel => 'انتخابگر حلقه';

  @override
  String get circleSelectorPlaceholder => 'یک حلقه انتخاب کن';

  @override
  String get circleSelectorNewCircle => 'حلقهٔ جدید';

  @override
  String get circleSelectorLoadError => 'بارگذاری حلقه‌ها ناموفق بود';

  @override
  String get circleSelectorStillLoading => 'هنوز در حال بارگذاری…';

  @override
  String get circleSelectorExpandedAnnouncement => 'فهرست حلقه‌ها باز شد';

  @override
  String get circleSelectorCollapsedAnnouncement => 'فهرست حلقه‌ها بسته شد';

  @override
  String get circleDetailsButtonTooltip => 'جزئیات حلقه';

  @override
  String get circleDetailsTitle => 'جزئیات حلقه';

  @override
  String circleDetailsMembersWithEpoch(String members, int epoch) {
    final intl.NumberFormat epochNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String epochString = epochNumberFormat.format(epoch);

    return '$members · دوره $epochString';
  }

  @override
  String circleDetailsMetaWithExpiry(String meta, String expiry) {
    return '$meta · انقضا $expiry';
  }

  @override
  String circleDetailsExpiryMinutesShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString دقیقه',
      one: '$countString دقیقه',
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
      other: '$countString ثانیه',
      one: '$countString ثانیه',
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
      other: 'حدود $countString دقیقه',
      one: 'حدود $countString دقیقه',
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
      other: '$countString ثانیه',
      one: '$countString ثانیه',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySemantics(String meta, String expiry) {
    return '$meta. Haven از رله‌ها می‌خواهد به‌روزرسانی‌های موقعیت مکانی‌ای را که به این حلقه می‌فرستی، پس از $expiry دور بیندازند.';
  }

  @override
  String get circleDetailsRelaysHeading => 'رله‌های این حلقه';

  @override
  String get circleDetailsNoRelays => '(چیزی ثبت نشده)';

  @override
  String get circleDetailsRelaysNote =>
      'به‌روزرسانی‌های رمزگذاری‌شدهٔ این حلقه از میان این رله‌ها می‌گذرند. این رله‌ها هنگام ساختن حلقه تعیین شده‌اند و فعلاً در Haven نمی‌شود عوضشان کرد؛ ویرایش فهرست رله‌هایت روی آن‌ها اثری ندارد.';

  @override
  String get circleDetailsAddMember => 'افزودن عضو';

  @override
  String get circleDetailsLeaveCircle => 'ترک حلقه';

  @override
  String get circleDetailsLeavingInProgress => 'در حال ترک حلقه…';

  @override
  String get leaveCircleDialogTitle => 'ترک حلقه';

  @override
  String get leaveCircleDialogBody =>
      'این حلقه ترک شود؟ دیگر موقعیت مکانی‌ات را برای اعضایش نمی‌فرستی و موقعیت آن‌ها را هم نمی‌بینی. آخرین موقعیتی که فرستاده‌ای تا یک روز روی گوشی‌هایشان می‌ماند. این کار قابل بازگشت نیست: برای پیوستن دوباره به دعوت تازه‌ای نیاز داری.';

  @override
  String get leaveDisbandedCircleDialogBody =>
      'این حلقه به پایان رسیده است، پس دیگر چیزی با آن به اشتراک گذاشته نمی‌شود. ترک حلقه آن را از این گوشی حذف می‌کند.';

  @override
  String get leaveRemovedCircleDialogBody =>
      'دیگر در این حلقه نیستی، پس چیزی با آن به اشتراک گذاشته نمی‌شود. ترک حلقه آن را از این گوشی حذف می‌کند.';

  @override
  String get leaveCircleDialogAdminNote =>
      'تو مدیر این حلقه‌ای. پیش از اینکه حلقه را ترک کنی، Haven تلاش می‌کند یکی دیگر از اعضا را مدیر کند تا حلقه بتواند به کارش ادامه دهد.';

  @override
  String get leaveCircleConfirm => 'ترک';

  @override
  String get leaveCircleIdentityUnavailable => 'هویت در دسترس نیست';

  @override
  String get leaveCircleSuccess => 'با موفقیت از حلقه خارج شدی';

  @override
  String get leaveCircleError => 'ترک حلقه ناموفق بود';

  @override
  String get legacyCircleRecreateCta => 'بازسازی حلقه';

  @override
  String get storageResetTitle => 'Haven به‌روزرسانی شده است';

  @override
  String get storageResetKept =>
      'هویتت تغییری نکرده است و نمایهٔ عمومی‌ای که پیش‌تر منتشر کرده‌ای همان‌طور باقی می‌ماند.';

  @override
  String get storageResetLost =>
      'برای انتقال به موتور رمزگذاری جدید Haven، حلقه‌هایی که پیش از این به‌روزرسانی ساخته شده بودند حذف شدند. آن‌ها را از نو بساز و اعضایشان را دوباره دعوت کن. نام‌های مستعاری که پیش از این به‌روزرسانی برای افراد گذاشته بودی و هر تغییری در نمایه که تا آن زمان ذخیره‌اش تمام نشده بود هم حذف شدند.';

  @override
  String get storageResetRelays =>
      'این به‌روزرسانی تنظیمات رله‌هایت را به پیش‌فرض‌های Haven برگرداند. تا وقتی ادامه ندهی یا از تنظیمات رله‌ها برنگردی، این تنظیمات منتشر نمی‌شوند؛ پس می‌توانی اول رله‌های خودت را اضافه کنی.';

  @override
  String get storageResetContinue => 'ادامه';

  @override
  String get storageResetOpenRelaySettings => 'تنظیمات رله‌ها';

  @override
  String get storageResetAcknowledgeFailed =>
      'Haven نتوانست پاسخت را ذخیره کند. تا وقتی ذخیره نشود، Haven تنظیمات رله‌ها و کلید دعوتت را منتشر نمی‌کند، پس فعلاً کسی نمی‌تواند دعوتت کند. دوباره تلاش کن، وگرنه Haven دفعهٔ بعد که باز شود دوباره می‌پرسد.';

  @override
  String get circlesPanelCollapsedAnnouncement => 'پنل حلقه‌ها بسته شد';

  @override
  String get circlesPanelExpandedAnnouncement => 'پنل حلقه‌ها باز شد';

  @override
  String get circlesPanelSlightlyOpenAnnouncement => 'پنل حلقه‌ها کمی باز است';

  @override
  String get circlesPanelHalfOpenAnnouncement => 'پنل حلقه‌ها نیمه‌باز است';

  @override
  String get circleMemberAnnouncementSelf => 'تو';

  @override
  String get circleMemberAnnouncementFallback => 'عضو';

  @override
  String get invitationsRefreshTooltip => 'تازه‌سازی دعوت‌ها';

  @override
  String get invitationsLoadError => 'نتوانستیم دعوت‌ها را بارگذاری کنیم';

  @override
  String invitationsNoticeRefused(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '$countString رلهٔ صندوق ورودی اجازه ندادند Haven دعوت‌هایت را بخواند، پس دعوتی که فقط به این رله‌ها فرستاده شود به دستت نمی‌رسد. در تنظیمات رله‌ها، آن‌ها را حذف کن یا رلهٔ دیگری اضافه کن.',
      one:
          'یک رلهٔ صندوق ورودی اجازه نداد Haven دعوت‌هایت را بخواند، پس دعوتی که فقط به همین رله فرستاده شود به دستت نمی‌رسد. در تنظیمات رله‌ها، آن را حذف کن یا رلهٔ دیگری اضافه کن.',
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
          '$countString دعوت رسید، اما ذخیره کردنشان روی این دستگاه ممکن نشد.',
      one: 'یک دعوت رسید، اما ذخیره کردنش روی این دستگاه ممکن نشد.',
    );
    return '$_temp0';
  }

  @override
  String get invitationsNoticeOffline =>
      'Haven نتوانست به رله‌های صندوق ورودی‌ات دسترسی پیدا کند، پس دعوت‌های تازه هنوز نمی‌توانند نمایش داده شوند.';

  @override
  String get invitationsNoticeIncomplete =>
      'Haven نتوانست بررسی همهٔ رله‌های صندوق ورودی‌ات را تمام کند، پس ممکن است برخی دعوت‌ها هنوز نمایش داده نشوند.';

  @override
  String get invitationsNoticeOpenRelaySettings => 'تنظیمات رله‌ها';

  @override
  String get invitationsEmptyTitle => 'دعوتی وجود ندارد';

  @override
  String get invitationsEmptyMessage =>
      'وقتی کسی تو را به یک حلقه دعوت کند، اینجا نمایش داده می‌شود.';

  @override
  String get refreshRingSemanticNoInbox =>
      'صندوق ورودی پیکربندی نشده است، تنظیمات رله را باز می‌کند';

  @override
  String refreshRingSemanticChecking(int checked, int total) {
    final intl.NumberFormat checkedNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String checkedString = checkedNumberFormat.format(checked);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return '$checkedString از $totalString رله بررسی شد';
  }

  @override
  String refreshRingSemanticInboxAll(int total) {
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    String _temp0 = intl.Intl.pluralLogic(
      total,
      locale: localeName,
      other: 'دعوت‌ها روی همهٔ $totalString رله بررسی شدند',
      one: 'دعوت‌ها روی رله بررسی شدند',
    );
    return '$_temp0';
  }

  @override
  String get refreshRingSemanticInboxNone =>
      'بررسی دعوت‌ها روی هیچ رله‌ای ممکن نشد';

  @override
  String refreshRingSemanticInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'دعوت‌ها روی $okString از $totalString رله بررسی شدند';
  }

  @override
  String get refreshRingAnnouncementChecking => 'در حال بررسی رله‌ها';

  @override
  String get refreshRingAnnouncementInboxAll =>
      'دعوت‌ها روی همهٔ رله‌ها بررسی شدند';

  @override
  String refreshRingAnnouncementInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'دعوت‌ها روی $okString از $totalString رله بررسی شدند';
  }

  @override
  String get refreshRingAnnouncementInboxNone =>
      'بررسی دعوت‌ها روی هیچ رله‌ای ممکن نشد';

  @override
  String get refreshRingAnnouncementNoInbox => 'صندوق ورودی پیکربندی نشده است';

  @override
  String get identityTitle => 'هویت';

  @override
  String get identityLoadError =>
      'هنگام بارگذاری هویت تو مشکلی پیش آمد. لطفاً دوباره تلاش کن.';

  @override
  String get identityMissingTitle => 'بدون هویت';

  @override
  String get identityMissingMessage =>
      'هویت تو از بین رفته است. برای ادامهٔ استفاده از Haven یک هویت تازه بساز.';

  @override
  String get identitySetUpCta => 'تنظیم هویت';

  @override
  String get identityUnreadableTitle => 'هویت هنوز در دسترس نیست';

  @override
  String get identityUnreadableMessage =>
      'Haven فعلاً نمی‌تواند هویتت را روی این گوشی بخواند. این به معنای از بین رفتن آن نیست: Haven به تلاش ادامه می‌دهد و به‌محض اینکه خواندنش ممکن شود، آن را اینجا نشان می‌دهد.';

  @override
  String get identityPublicKeyQrTitle => 'کد QR کلید عمومی';

  @override
  String get identityPublicKeyQrSubtitle =>
      'این‌گونه دیگران تو را به حلقه‌ها دعوت می‌کنند';

  @override
  String get identityAdvancedTitle => 'پیشرفته';

  @override
  String get identityAdvancedSubtitle => 'کلید عمومی، کلید خصوصی، حذف';

  @override
  String get profileIsPublicNoticeTitle => 'نمایه‌ات عمومی است';

  @override
  String get profileIsPublicNoticeBody =>
      'نام نمایشی و عکس تو برای هر کسی روی شبکهٔ Nostr دیده می‌شوند، نه فقط اعضای حلقه‌هایت. فقط چیزهایی را به اشتراک بگذار که با عمومی‌شدنشان راحت هستی.';

  @override
  String get identityAdvancedExportError =>
      'استخراج کلید خصوصی ناموفق بود. لطفاً دوباره تلاش کن.';

  @override
  String get identityAdvancedDeleteTitle => 'هویت حذف شود؟';

  @override
  String get identityAdvancedDeleteBody =>
      'این کار هویت تو و همهٔ داده‌های حلقه‌ها را از این گوشی حذف می‌کند. هر چه پیش‌تر با آن منتشر شده، همان‌جا که هست می‌ماند: نام و کلیدهایت روی رله‌هایی که آن‌ها را دارند، و عکست روی هر میزبان تصویری که به آن آپلود شده است. اگر می‌خواهی بتوانی هویتت را بازیابی کنی، مطمئن شو که از کلید خصوصی‌ات پشتیبان گرفته‌ای.';

  @override
  String get identityAdvancedDeleteConfirm => 'حذف';

  @override
  String get identityAdvancedDeletedSnack => 'هویت حذف شد';

  @override
  String get identityAdvancedDeleteError =>
      'حذف هویت ناموفق بود. لطفاً دوباره تلاش کن.';

  @override
  String get identityAdvancedDeletingProgress => 'در حال حذف هویتت…';

  @override
  String identityAdvancedCopiedToClipboard(String label) {
    return '$label در کلیپ‌بورد کپی شد';
  }

  @override
  String get identityAdvancedSecretCopiedWarning =>
      'کلید خصوصی کپی شد. هشدار: برنامه‌های دیگر ممکن است کلیپ‌بورد تو را بخوانند. آن را در جایی امن جای‌گذاری کن و کلیپ‌بوردت را پاک کن.';

  @override
  String get identityAdvancedMissingBody => 'هیچ هویتی تنظیم نشده است.';

  @override
  String get identityAdvancedPublicKeyLabel => 'کلید عمومی';

  @override
  String get identityAdvancedPublicKeyHexLabel => 'کلید عمومی (hex)';

  @override
  String get identityAdvancedCopyValue => 'کلید عمومی';

  @override
  String get identityAdvancedCopyPublicKeyTooltip => 'کپی کلید عمومی';

  @override
  String get identityAdvancedCopyHexTooltip => 'کپی hex';

  @override
  String get identityAdvancedSecretKeyTitle => 'کلید خصوصی';

  @override
  String get identityAdvancedSecretKeyWarning =>
      'کلید خصوصی تو دسترسی کامل به هویتت را می‌دهد. هرگز آن را با کسی به اشتراک نگذار.';

  @override
  String get identityAdvancedRevealSecretKey => 'نمایش کلید خصوصی';

  @override
  String get identityAdvancedHideSecretKey => 'پنهان کردن کلید خصوصی';

  @override
  String get identityAdvancedCopySecretKeyTooltip => 'کپی کلید خصوصی';

  @override
  String get identityAdvancedDeleteIdentityCta => 'حذف هویت';

  @override
  String get qrCodeLoadError =>
      'هنگام بارگذاری کلید عمومی تو مشکلی پیش آمد. لطفاً دوباره تلاش کن.';

  @override
  String get qrCodeYourPublicKeyLabel => 'کلید عمومی تو';

  @override
  String get qrCodeWhatIsThisTitle => 'این چیست؟';

  @override
  String get qrCodeExplainerKeys =>
      'Haven روی Nostr اجرا می‌شود، یک شبکهٔ باز که هیچ حساب شرکتی یا ثبت‌نامی پشت آن نیست. هویت تو فقط یک جفت کلید است: یک کلید خصوصی که تنها در اختیار توست، و این کلید عمومی که از آن ساخته شده است.';

  @override
  String get qrCodeExplainerUsername =>
      'کلید عمومی تو مثل یک نام کاربری کار می‌کند که به اشتراک گذاشتنش امن است. مردم این کد را اسکن می‌کنند، یا کلید عمومی‌ات را جای‌گذاری می‌کنند، تا تو را به یک حلقه دعوت کنند. به اشتراک گذاشتنش نمی‌تواند لو بدهد کجایی. نام نمایشی و عکست از پیش عمومی‌اند، پس این چیزی به آن نمی‌افزاید.';

  @override
  String get displayNameCardTitle => 'نام نمایشی';

  @override
  String get displayNameCardLoadError =>
      'نتوانستیم نام نمایشی تو را بارگذاری کنیم. بعداً دوباره تلاش کن.';

  @override
  String get displayNameCardHint => 'نام نمایشی‌ات را وارد کن';

  @override
  String get displayNameCardSavedLabel => 'نام نمایشی ذخیره شد';

  @override
  String get displayNameCardSaveLabel => 'ذخیرهٔ نام نمایشی';

  @override
  String get displayNameCardSavingLabel => 'در حال ذخیرهٔ نام نمایشی';

  @override
  String get displayNameCardRetryLabel => 'ذخیره ناموفق بود. تلاش دوباره';

  @override
  String get displayNameCardSavedAnnouncement => 'نام نمایشی ذخیره شد';

  @override
  String get displayNameCardSaveFailedAnnouncement =>
      'ذخیره ناموفق بود، دوباره تلاش کن';

  @override
  String get npubQrCopiedSnack => 'کلید عمومی در کلیپ‌بورد کپی شد';

  @override
  String get npubQrCopyButton => 'کپی کلید عمومی';

  @override
  String get circleMemberPublicKeyCopied => 'کلید عمومی در کلیپ‌بورد کپی شد';

  @override
  String get circleMemberCopyPublicKeyHint => 'کپی کلید عمومی';

  @override
  String get circleMemberSetNicknameMenuItem => 'تعیین نام مستعار';

  @override
  String get circleMemberCopyPublicKeyMenuItem => 'کپی کلید عمومی';

  @override
  String get memberProfileRefreshErrorGeneric =>
      'نتوانستیم نمایه‌ها را تازه‌سازی کنیم. لطفاً دوباره تلاش کن.';

  @override
  String get memberDetailSheetTitle => 'جزئیات عضو';

  @override
  String get memberNicknameSheetHint => 'یک نام مستعار وارد کن';

  @override
  String get memberNicknameSheetLabel => 'نام مستعار';

  @override
  String get memberNicknameSheetSave => 'ذخیرهٔ نام مستعار';

  @override
  String get memberNicknameSheetClear => 'پاک کردن نام مستعار';

  @override
  String get memberNicknameSheetSavedAnnouncement => 'نام مستعار ذخیره شد';

  @override
  String get memberNicknameSheetClearedAnnouncement => 'نام مستعار پاک شد';

  @override
  String get memberNicknameSheetSavedLabel => 'نام مستعار ذخیره شد';

  @override
  String get memberNicknameSheetNoneLabel => 'نام مستعاری تنظیم نشده';

  @override
  String get memberNicknameSheetSavingLabel => 'در حال ذخیرهٔ نام مستعار';

  @override
  String get memberNicknameSheetRetryLabel =>
      'نام مستعار ذخیره نشد. تلاش دوباره';

  @override
  String get memberNicknameSheetSaveFailedAnnouncement =>
      'نام مستعار ذخیره نشد، دوباره تلاش کن';

  @override
  String get npubQrScanLabel => 'برای افزودن من اسکن کن';

  @override
  String get npubQrSemanticsLabel => 'کد QR کلید عمومی تو';

  @override
  String get photoHeaderRemoveTitle => 'عکس نمایه حذف شود؟';

  @override
  String get photoHeaderRemoveBody =>
      'این کار عکس تو را از نمایهٔ عمومی‌ات برمی‌دارد. فایل تصویر روی هر سروری که به آن آپلود شده است می‌ماند، و نسخه‌هایی که دیگران پیش‌تر دانلود کرده‌اند نزد خودشان می‌ماند.';

  @override
  String get photoHeaderEditPhoto => 'ویرایش عکس';

  @override
  String get photoHeaderRemove => 'حذف';

  @override
  String get photoHeaderViewPhotoSemantics => 'دیدن عکس نمایه';

  @override
  String get photoHeaderAddPhotoSemantics => 'افزودن عکس نمایه';

  @override
  String get photoHeaderChangePhotoSemantics => 'تغییر عکس نمایه';

  @override
  String get avatarPickerPhotoUpdatedAnnouncement => 'عکس به‌روزرسانی شد.';

  @override
  String get avatarPickerPhotoRemoved => 'عکس حذف شد.';

  @override
  String get avatarPickerRemoveError =>
      'نتوانستیم عکس تو را حذف کنیم. لطفاً دوباره تلاش کن.';

  @override
  String get avatarPickerUpdateError =>
      'نتوانستیم عکس تو را به‌روزرسانی کنیم. لطفاً دوباره تلاش کن.';

  @override
  String get avatarPickerCropTitle => 'برش عکس';

  @override
  String get avatarPickerCropDone => 'انجام شد';

  @override
  String get avatarPickerCropCancel => 'لغو';

  @override
  String get avatarFullscreenClose => 'بستن';

  @override
  String get avatarFullscreenSemantics => 'عکس نمایه، تمام‌صفحه';

  @override
  String get avatarFullscreenLoadError => 'نتوانستیم عکس را بارگذاری کنیم';

  @override
  String get mapLocationOffMessage =>
      'موقعیت مکانی را روشن کن تا خودت و حلقه‌هایت را روی نقشه ببینی.';

  @override
  String get mapGettingLocation => 'در حال دریافت موقعیت مکانی...';

  @override
  String get mapLocationOffTitle => 'موقعیت مکانی خاموش است';

  @override
  String get mapLocationErrorTitle => 'خطای موقعیت مکانی';

  @override
  String get mapLocationUnavailable => 'موقعیت مکانی موقتاً در دسترس نیست';

  @override
  String get mapLocationNoPermissionTitle =>
      'Haven به موقعیت مکانی‌ات دسترسی ندارد';

  @override
  String get mapLocationSharingStoppedServiceOff =>
      'موقعیت مکانی روی این دستگاه خاموش است، پس Haven اشتراک‌گذاری آن با حلقه‌هایت را متوقف کرده است. برای شروع دوباره، موقعیت مکانی را روشن کن.';

  @override
  String get mapLocationSharingStoppedPermission =>
      'Haven دیگر مجوز استفاده از موقعیت مکانی‌ات را ندارد، پس اشتراک‌گذاری متوقف شده است. برای شروع دوباره، دسترسی به موقعیت مکانی را مجاز کن.';

  @override
  String get mapLocationSharingStoppedPermissionSettings =>
      'در تنظیمات سیستم، دسترسی Haven به موقعیت مکانی مجاز نیست، پس اشتراک‌گذاری متوقف شده است. برای شروع دوباره، همان‌جا آن را مجاز کن.';

  @override
  String get mapLocationSharingStoppedBoth =>
      'Haven اشتراک‌گذاری موقعیت مکانی‌ات را متوقف کرده است. موقعیت مکانی را روی این دستگاه روشن کن و دسترسی Haven به آن را مجاز کن.';

  @override
  String get mapLocationSharingStoppedUnknown =>
      'Haven دیگر موقعیت مکانی‌ات را دریافت نمی‌کند، پس اشتراک‌گذاری متوقف شده است. بررسی کن که موقعیت مکانی روشن باشد و Haven اجازهٔ استفاده از آن را داشته باشد.';

  @override
  String get mapLocationAccessRestoredAnnouncement =>
      'دسترسی به موقعیت مکانی برقرار شد. Haven دوباره موقعیت مکانی‌ات را به اشتراک می‌گذارد.';

  @override
  String get clockSkewTitle => 'ساعت این گوشی درست نیست';

  @override
  String get clockSkewBodyRejected =>
      'این گوشی روی آنچه Haven می‌فرستد زمانی را ثبت می‌کند که رله‌ها آن را نمی‌پذیرند، پس ممکن است موقعیت مکانی‌ات به حلقه‌هایت نرسد و ممکن است دیگران نتوانند دعوتت کنند. برای رفع این مشکل، در تنظیمات سیستم تنظیم خودکار تاریخ و ساعت را روشن کن.';

  @override
  String get clockSkewBodyBehind =>
      'ساعت این گوشی از بقیهٔ حلقه‌هایت عقب است، پس موقعیت‌هایی که این گوشی می‌فرستد زودتر از موعد منقضی می‌شوند و ممکن است حلقه‌هایت برخی یا همهٔ آن‌ها را نبینند. برای رفع این مشکل، در تنظیمات سیستم تنظیم خودکار تاریخ و ساعت را روشن کن.';

  @override
  String get clockSkewResolvedAnnouncement => 'مشکل ساعت برطرف شد.';

  @override
  String get clockSkewTitleDisagreement =>
      'ساعتی در یکی از حلقه‌هایت درست نیست';

  @override
  String get clockSkewBodyDisagreement =>
      'ساعت این گوشی و ساعت یکی دیگر از اعضا دو دقیقه یا بیشتر با هم اختلاف دارند. اگر ساعت این گوشی درست نباشد، ممکن است موقعیت مکانی‌ات پیش از آنکه کسی آن را ببیند منقضی شود. برای اینکه مطمئن شوی مشکل از این گوشی نیست، در تنظیمات سیستم تنظیم خودکار تاریخ و ساعت را روشن کن.';

  @override
  String get clockSkewDisagreementResolvedAnnouncement =>
      'هشدار ساعت برطرف شد.';

  @override
  String get sharingHealthTitleStopped =>
      'اشتراک‌گذاری موقعیت مکانی متوقف شده است';

  @override
  String get sharingHealthTitleNotSending =>
      'موقعیت مکانی‌ات به اشتراک گذاشته نمی‌شود';

  @override
  String get sharingHealthTitleNotReceiving =>
      'موقعیت مکانی دیگران را دریافت نمی‌کنی';

  @override
  String sharingHealthNoUpdatesMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'حدود $countString دقیقه بدون به‌روزرسانی',
      one: 'حدود $countString دقیقه بدون به‌روزرسانی',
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
      other: 'حدود $countString ساعت بدون به‌روزرسانی',
      one: 'حدود $countString ساعت بدون به‌روزرسانی',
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
      other: 'حدود $countString روز بدون به‌روزرسانی',
      one: 'حدود $countString روز بدون به‌روزرسانی',
    );
    return '$_temp0';
  }

  @override
  String get sharingHealthRepairAction => 'رفع مشکل';

  @override
  String get sharingHealthRepairScheduled =>
      'وقتی دیگر هیچ تغییری برای این حلقه از راه نرسد، Haven مشکل حلقه را رفع خواهد کرد. دیگران وقتی هماهنگ می‌شوند که گوشی‌هایشان پیامِ رفع مشکل را دریافت کرده باشند.';

  @override
  String get sharingHealthRepairNothingToDo =>
      'فعلاً چیزی برای رفع کردن نیست. Haven به تلاش ادامه می‌دهد.';

  @override
  String get sharingHealthRepairUnresolvedAnnouncement =>
      'اشتراک‌گذاری موقعیت مکانی هنوز کار نمی‌کند.';

  @override
  String get sharingHealthResumedAnnouncement =>
      'اشتراک‌گذاری موقعیت مکانی دوباره کار می‌کند.';

  @override
  String get sharingHealthTitleQuarantined =>
      'Haven فعلاً نمی‌تواند این حلقه را باز کند';

  @override
  String get sharingHealthBodyQuarantined =>
      'هنگام بارگذاری این حلقه روی این گوشی مشکلی پیش آمد. حلقه هنوز اینجاست.';

  @override
  String get sharingHealthTitleDisbanded => 'این حلقه به پایان رسیده است';

  @override
  String get sharingHealthBodyDisbanded =>
      'یکی از مدیران، این حلقه را به پایان رسانده است، پس دیگر چیزی با آن به اشتراک گذاشته نمی‌شود. برای حذف آن از این گوشی، حلقه را ترک کن.';

  @override
  String get sharingHealthTitleRemoved => 'دیگر در این حلقه نیستی';

  @override
  String get sharingHealthBodyRemoved =>
      'دیگر چیزی با این حلقه به اشتراک گذاشته نمی‌شود. اگر دوباره دعوت شوی، با پذیرفتن دعوت، حلقه به اینجا برمی‌گردد. برای حذف آن از این گوشی، حلقه را ترک کن.';

  @override
  String get sharingHealthQuarantineRetryHint =>
      'دوباره برای بارگذاری این حلقه تلاش می‌کند';

  @override
  String get sharingHealthQuarantineRetryFailedAnnouncement =>
      'Haven هنوز نمی‌تواند این حلقه را باز کند.';

  @override
  String get sharingHealthTitleUnrecoverable =>
      'این حلقه روی این گوشی از کار افتاده است';

  @override
  String get sharingHealthBodyUnrecoverable =>
      'Haven دیگر نمی‌تواند روی این گوشی در این حلقه به‌روزرسانی بفرستد یا دریافت کند. از یکی از مدیران حلقه بخواه تو را حذف کند و دوباره اضافه کند. اگر هیچ‌کس نتواند، یک حلقهٔ تازه با همان افراد بساز.';

  @override
  String get sharingHealthTitleStalled =>
      'Haven نمی‌تواند به‌روزرسانی‌های این حلقه را بخواند';

  @override
  String get sharingHealthBodyStalled =>
      'به نظر می‌رسد این گوشی یکی از تغییرات حلقه را از دست داده و نتوانسته آن را روی رله‌ها پیدا کند. از یکی از مدیران حلقه بخواه تو را حذف کند و دوباره اضافه کند. اگر هیچ‌کس نتواند، یک حلقهٔ تازه با همان افراد بساز.';

  @override
  String get sharingHealthTitlePaused =>
      'Haven این حلقه را به حالت تعلیق درآورده است';

  @override
  String get sharingHealthBodyCollision =>
      'Haven روی این گوشی مشکلی در این حلقه پیدا کرد و برای اینکه موقعیت مکانی‌ات خصوصی بماند، اشتراک‌گذاری با آن را متوقف کرد. تنها راه رفع این مشکل، ترک حلقه است. برای پیوستن دوباره به آن، به دعوت تازه‌ای نیاز داری.';

  @override
  String get sharingHealthBodyCannotCheck =>
      'Haven نتوانست این حلقه را روی این گوشی بررسی کند، پس برای اینکه موقعیت مکانی‌ات خصوصی بماند، اشتراک‌گذاری با آن را موقتاً متوقف کرد. خودش دوباره آن را بررسی می‌کند.';

  @override
  String get sharingHealthTitleLeaving => 'در حال ترک این حلقه هستی';

  @override
  String get sharingHealthBodyLeaving =>
      'تا وقتی Haven کار ترک این حلقه را تمام نکرده، چیزی با آن به اشتراک گذاشته نمی‌شود. این کار ممکن است حدود یک روز طول بکشد. وقتی تمام شد، حلقه از این گوشی حذف می‌شود.';

  @override
  String get sharingHealthBodyRemovalUnmade =>
      'حذفی که خواسته بودی انجام نشد، برای همین Haven اشتراک‌گذاری موقعیت مکانی‌ات با این حلقه را متوقف کرده است تا موقعیتت به هر کسی که خواستی حذفش کنی نرسد.';

  @override
  String get sharingHealthBodyRemovalUnmadeNoNotice =>
      'حذفی که خواسته بودی انجام نشد، برای همین Haven اشتراک‌گذاری موقعیت مکانی‌ات با این حلقه را متوقف کرده است تا موقعیتت به هر کسی که خواستی حذفش کنی نرسد. فهرست اعضا را باز کن تا ببینی چه کسانی هنوز در حلقه‌اند.';

  @override
  String get sharingHealthBodyDepartureDue =>
      'کسی این حلقه را ترک کرده و خروجش هنوز کامل نشده است. تا وقتی کامل نشده، Haven موقعیت مکانی‌ات را با این حلقه به اشتراک نمی‌گذارد.';

  @override
  String get sharingHealthTitleBackgroundPaused =>
      'اشتراک‌گذاری در پس‌زمینه برای این حلقه متوقف شده است';

  @override
  String get sharingHealthBodyAwaitsForeground =>
      'رله‌های این حلقه وقتی Haven در پس‌زمینه بود تغییر کردند. Haven این جابه‌جایی را وقتی باز است کامل می‌کند. اگر Haven مجاز باشد اشتراک‌گذاری را خودبه‌خود دوباره شروع کند، در پس‌زمینه هم آن را کامل می‌کند. تا وقتی این کار تمام نشده، اشتراک‌گذاری با این حلقه در پس‌زمینه انجام نمی‌شود.';

  @override
  String get sharingHealthBodyAwaitingRelays =>
      'تغییری در این حلقه منتظر تأیید یک رله است. تا وقتی این تأیید نیاید، Haven موقعیت مکانی‌ات را برای این حلقه نمی‌فرستد و موقعیت‌های تازه را هم از آن نشان نمی‌دهد. Haven تا وقتی باز است، به تلاش ادامه می‌دهد. اگر Haven مجاز باشد اشتراک‌گذاری را خودبه‌خود دوباره شروع کند، در پس‌زمینه هم به تلاش ادامه می‌دهد.';

  @override
  String get sharingHealthTitleRelaysRequireAuth =>
      'رله‌های این حلقه پیام‌های Haven را نمی‌پذیرند';

  @override
  String get sharingHealthBodyRelaysRequireAuth =>
      'رله‌های این حلقه فقط از برنامه‌هایی پیام می‌پذیرند که نزد آن‌ها احراز هویت کنند. Haven برای فرستادن پیام‌های حلقه احراز هویت نمی‌کند، چون با این کار رله‌ها می‌فهمند چه کسی این پیام‌ها را می‌فرستد. برای همین موقعیت مکانی‌ات و تغییرهایت نمی‌توانند به این حلقه برسند. برای ادامهٔ اشتراک‌گذاری با این افراد، یک حلقهٔ تازه بساز.';

  @override
  String get sharingHealthBodyAcknowledged =>
      'یک رله تغییری در این حلقه را پذیرفته و Haven در حال نهایی کردن آن است. تا آن موقع، به‌روزرسانی‌های این حلقه در انتظار می‌مانند.';

  @override
  String get sharingHealthBodyStagedWithoutRecord =>
      'ذخیرهٔ تغییری در این حلقه ممکن نشد، پس فرستاده هم نشد. Haven به آن رسیدگی می‌کند، حداکثر تا دفعهٔ بعد که راه‌اندازی شود؛ تا آن موقع، به‌روزرسانی‌های این حلقه در انتظار می‌مانند.';

  @override
  String get sharingHealthBodyStoredInput =>
      'این گوشی به‌روزرسانی‌هایی برای این حلقه دارد که نتوانسته پردازششان کند. تا وقتی این کار را نکرده، Haven موقعیت مکانی‌ات را با این حلقه به اشتراک نمی‌گذارد.';

  @override
  String get sharingHealthBodySessionHeld =>
      'Haven هنوز در حال بستن آخرین اتصالش است، برای همین اشتراک‌گذاری موقعیت مکانی موقتاً متوقف شده است. وقتی این کار تمام شود، اشتراک‌گذاری از سر گرفته می‌شود. راه‌اندازی دوبارهٔ گوشی‌ات همیشه این وضعیت را برطرف می‌کند.';

  @override
  String get sharingHealthRepairHintAnyMember =>
      'دوباره به رله‌ها وصل می‌شود، فرستادن موقعیت مکانی‌ات را دوباره امتحان می‌کند و ممکن است کلیدهای رمزگذاری تازه‌ای به این حلقه بدهد';

  @override
  String get sharingHealthAttentionAnnouncement =>
      'اشتراک‌گذاری موقعیت مکانی در این حلقه نیازمند توجه است. برای دیدن دلیلش، جزئیات حلقه را باز کن.';

  @override
  String changeNoticeArrivedAnnouncement(String circleName) {
    return 'موردی دربارهٔ تغییرات اخیر حلقهٔ $circleName نیازمند توجه توست. جزئیات آن حلقه را باز کن تا آن را بخوانی.';
  }

  @override
  String get circleDetailsAttentionTooltip => 'جزئیات حلقه، نیازمند توجه';

  @override
  String circleRowAttentionSemantics(String circleName) {
    return '$circleName، نیازمند توجه';
  }

  @override
  String get changeNoticeHeading => 'تغییرات این حلقه';

  @override
  String get changeNoteRemovalUndone =>
      'تغییری در این حلقه به نتیجه نرسید. اگر این تغییر کسی را حذف می‌کرد، آن شخص هنوز در حلقه است و می‌تواند آنچه را با این حلقه به اشتراک گذاشته می‌شود ببیند.';

  @override
  String get changeNoteChangeUndone =>
      'تغییری در این حلقه به نتیجه نرسید، پس چیزی تغییر نکرد. اگر این تغییر از طرف تو بود و هنوز آن را می‌خواهی، دوباره انجامش بده.';

  @override
  String get changeNoteMayBeOutOfStep =>
      'ممکن است تغییری در این حلقه بی‌آنکه این گوشی بداند به دیگران رسیده باشد، پس ممکن است این گوشی با آن‌ها هماهنگ نباشد.';

  @override
  String get changeNoteReinviteOwed =>
      'کسی که دعوتش کردی در فهرست این حلقه هست، اما نمی‌تواند بپیوندد، چون Haven نمی‌تواند دعوتش را بفرستد. او را حذف کن و دوباره اضافه کن.';

  @override
  String get changeNoteChangeUnrecorded =>
      'ذخیرهٔ تغییری در این حلقه ممکن نشد، پس فرستاده هم نشد.';

  @override
  String get changeNoteQueuedChangeDropped =>
      'تغییری که در این حلقه در انتظار انجام بود لغو شد، چون دیگر نمی‌شد آن را همان‌طور که خواسته شده بود انجام داد. ممکن است پیش‌تر از راه دیگری انجام شده باشد.';

  @override
  String get changeNoteQueuedChangesHeld =>
      'برخی تغییرات این حلقه هنوز در انتظار انجام‌اند.';

  @override
  String get changeNoteQueuedRemovalDropped =>
      'حذفی که در این حلقه خواسته بودی انجام نشد. ممکن است هر کسی که خواستی حذفش کنی هنوز در حلقه باشد.';

  @override
  String get changeNoteChangeWithdrawn =>
      'تغییر یکی دیگر از اعضا در این حلقه جای یکی از تغییرهای تو را گرفت، پس تغییر تو انجام نشد. اگر هنوز آن را می‌خواهی، دوباره انجامش بده.';

  @override
  String get changeNoteWelcomeOwed =>
      'Haven نتوانست مطمئن شود که دعوتی به این حلقه فرستاده شده است. اگر آن شخص نپیوسته است، او را حذف کن و دوباره اضافه کن تا دعوت تازه‌ای فرستاده شود. اگر این کار کمکی نکرد، شاید لازم باشد آن شخص رله‌هایی را که از آن‌ها دعوت دریافت می‌کند عوض کند.';

  @override
  String get changeNoteWelcomeTooLarge =>
      'فرستادن دعوتی به این حلقه ممکن نشد، چون حجم آن برای تک‌تک رله‌هایی که شخص دعوت‌شده از آن‌ها دعوت دریافت می‌کند بیش از حد زیاد است. فقط با دوباره اضافه کردن او مشکل حل نمی‌شود. اول، او باید دعوت‌هایش را از رله‌ای دریافت کند که پیام‌های حجیم‌تر را می‌پذیرد. بعد می‌توانی او را حذف کنی و دوباره اضافه کنی.';

  @override
  String get changeNoteCircleFull =>
      'دعوتی از این حلقه که در انتظار فرستاده شدن بود لغو شد، چون حلقه نمی‌تواند به همهٔ کسانی که قرار بود با آن اضافه شوند جا بدهد. هیچ‌کس اضافه نشد.';

  @override
  String get changeNoteUnreadLocation =>
      'برخی از به‌روزرسانی‌های اخیری که به این حلقه فرستاده شده‌اند، روی این گوشی قابل باز کردن نبودند.';

  @override
  String get changeNoticeStillInCircleLabel => 'هنوز در حلقه:';

  @override
  String get changeNoticeRemoveAgain => 'حذف دوباره';

  @override
  String get changeNoticeReviewMembers => 'بررسی اعضا';

  @override
  String get changeNoticeKeepMembers => 'در حلقه نگهشان دار';

  @override
  String get changeNoticeKeepConfirmTitle => 'در حلقه نگهشان می‌داری؟';

  @override
  String get changeNoticeKeepConfirmBody =>
      'Haven دیگر به‌خاطر این حذف، اشتراک‌گذاری با این حلقه را متوقف نمی‌کند. هر کسی که خواستی حذفش کنی و هنوز در حلقه است، در آن می‌ماند و هر وقت Haven موقعیت مکانی‌ات را با این حلقه به اشتراک بگذارد، می‌تواند آن را ببیند.';

  @override
  String get changeNoticeKeepConfirmAction => 'نگهشان دار';

  @override
  String circleMemberLastSeenMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'آخرین بار $countString دقیقه پیش دیده شد',
      one: 'آخرین بار $countString دقیقه پیش دیده شد',
    );
    return '$_temp0';
  }

  @override
  String get mapThisLocation => 'این موقعیت';

  @override
  String get mapMemberFallbackName => 'عضو';

  @override
  String mapOpenInAppleMapsTitle(String label) {
    return '‏$label در Apple Maps باز شود؟';
  }

  @override
  String get mapOpenInAppleMapsBody =>
      'فقط مختصات نقشه به Apple Maps فرستاده می‌شود، هرگز نام یا هویتی فرستاده نمی‌شود.';

  @override
  String get mapOpenInAppleMapsConfirm => 'باز کردن در Apple Maps';

  @override
  String get mapOpenMapsError => 'نتوانستیم Maps را باز کنیم';

  @override
  String get mapControlsZoomIn => 'بزرگ‌نمایی';

  @override
  String get mapControlsZoomOut => 'کوچک‌نمایی';

  @override
  String get mapControlsRecenter => 'بازگرداندن به مرکز';

  @override
  String get mapControlsRecenterFab => 'بازگرداندن به موقعیت من';

  @override
  String get mapAttributionCreditsButton => 'اعتبارها و مجوز نقشه';

  @override
  String get userLocationMarkerSemantics => 'نشانگر موقعیت تو';

  @override
  String userLocationMarkerApproximateSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'موقعیت تقریبی تو، مربوط به $countString دقیقه پیش',
      one: 'موقعیت تقریبی تو، مربوط به $countString دقیقه پیش',
      zero: 'موقعیت تقریبی تو، مربوط به کمتر از یک دقیقه پیش',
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
      other: '$countString دقیقه پیش',
      one: '$countString دقیقه پیش',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerNamedSemantics(String name) {
    return 'نشانگر عضو $name';
  }

  @override
  String get memberMarkerGenericSemantics => 'نشانگر عضو';

  @override
  String memberMarkerLastSeenSemantics(String base, String age) {
    return '$base، آخرین بار دیده‌شده $age';
  }

  @override
  String memberMarkerOffScreenSemantics(String name, String direction) {
    return '$name در سمت $direction خارج از صفحه است؛ برای دیدن ضربه بزن';
  }

  @override
  String memberMarkerOffScreenGenericSemantics(String direction) {
    return 'یک عضو در سمت $direction خارج از صفحه است؛ برای دیدن ضربه بزن';
  }

  @override
  String get compassNorth => 'شمال';

  @override
  String get compassNorthEast => 'شمال شرقی';

  @override
  String get compassEast => 'شرق';

  @override
  String get compassSouthEast => 'جنوب شرقی';

  @override
  String get compassSouth => 'جنوب';

  @override
  String get compassSouthWest => 'جنوب غربی';

  @override
  String get compassWest => 'غرب';

  @override
  String get compassNorthWest => 'شمال غربی';

  @override
  String get commonAdd => 'افزودن';

  @override
  String get addRelaySheetTitleInbox => 'افزودن رلهٔ صندوق ورودی';

  @override
  String get addRelaySheetTitleKeyPackage => 'افزودن رلهٔ KeyPackage';

  @override
  String get addRelaySheetTitleProfile => 'افزودن رلهٔ نمایه';

  @override
  String get addRelaySheetHint => 'wss://relay.example.com';

  @override
  String get addRelaySheetPasteTooltip => 'جای‌گذاری از کلیپ‌بورد';

  @override
  String get addRelaySheetErrorEmpty => 'یک آدرس رله وارد کن.';

  @override
  String get addRelaySheetErrorInsecureScheme =>
      'از ‏wss://‏ استفاده کن تا ترافیک به این رله رمزگذاری شود.';

  @override
  String get addRelaySheetErrorHasCredentials =>
      'آدرس رله نباید حاوی اطلاعات ورود باشد.';

  @override
  String get addRelaySheetErrorInvalidFormat =>
      'یک آدرس رله مانند ‏wss://relay.example.com‏ وارد کن.';

  @override
  String get avatarSemanticsLabel => 'آواتار کاربر';

  @override
  String avatarSemanticsFor(String initials) {
    return 'برای $initials';
  }

  @override
  String get avatarSemanticsOnline => 'آنلاین';

  @override
  String get avatarSemanticsOffline => 'آفلاین';
}
