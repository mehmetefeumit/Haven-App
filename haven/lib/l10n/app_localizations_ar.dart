// ignore: unused_import
import 'package:intl/intl.dart' as intl;
import 'app_localizations.dart';

// ignore_for_file: type=lint

/// The translations for Arabic (`ar`).
class AppLocalizationsAr extends AppLocalizations {
  AppLocalizationsAr([String locale = 'ar']) : super(locale);

  @override
  String get appearanceTitle => 'المظهر';

  @override
  String get appearanceThemeHeader => 'السمة';

  @override
  String get appearanceThemeSystem => 'الافتراضي للنظام';

  @override
  String get appearanceThemeSystemSubtitle => 'مطابقة إعدادات جهازك';

  @override
  String get appearanceThemeLight => 'فاتح';

  @override
  String get appearanceThemeLightSubtitle => 'استخدام السمة الفاتحة دائمًا';

  @override
  String get appearanceThemeDark => 'داكن';

  @override
  String get appearanceThemeDarkSubtitle => 'استخدام السمة الداكنة دائمًا';

  @override
  String get appearanceLanguageTitle => 'اللغة';

  @override
  String get languageSystemDefault => 'الافتراضي للنظام';

  @override
  String get commonTryAgain => 'إعادة المحاولة';

  @override
  String get commonDismiss => 'تجاهل';

  @override
  String get commonSettings => 'الإعدادات';

  @override
  String get commonInvitations => 'الدعوات';

  @override
  String commonPendingInvitations(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString دعوة معلّقة',
      many: '$countString دعوة معلّقة',
      few: '$countString دعوات معلّقة',
      two: 'دعوتان معلّقتان',
      one: 'دعوة معلّقة واحدة',
      zero: 'لا دعوات معلّقة',
    );
    return '$_temp0';
  }

  @override
  String get commonBack => 'رجوع';

  @override
  String get commonContinue => 'متابعة';

  @override
  String get commonSkip => 'تخطٍّ';

  @override
  String get commonRetry => 'إعادة المحاولة';

  @override
  String onboardingStepOf(int current, int total) {
    final intl.NumberFormat currentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String currentString = currentNumberFormat.format(current);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'الخطوة $currentString من $totalString';
  }

  @override
  String get onboardingAppName => 'Haven';

  @override
  String get onboardingWelcomeHeadline => 'مشاركة موقع خاصة ومقاوِمة للرقابة.';

  @override
  String get onboardingWelcomeCta => 'ابدأ الآن';

  @override
  String get onboardingValueProp1Title => 'دوائرك وحدها تستطيع رؤيتك';

  @override
  String get onboardingValueProp2Title => 'لا يستطيع أحد إيقافه';

  @override
  String get onboardingValueProp3Title => 'لا حاجة إلى حساب';

  @override
  String get onboardingValueProp1Summary =>
      'مُشفَّر على جهازك، فلا يستطيع قراءته سوى الدوائر التي تختارها. وحتى المُرحِّلات التي تنقله لا تستطيع قراءته.';

  @override
  String get onboardingValueProp2Summary =>
      'بلا خادم مركزي. يعمل على مُرحِّلات مستقلة. يشغّلها أناس كثيرون، فلا تستطيع شركة واحدة إيقافه.';

  @override
  String get onboardingValueProp3Summary =>
      'بلا بريد أو هاتف أو تسجيل. مفتاحك السري لا يغادر هاتفك أبدًا. احتفظ بالاسم المجهول الذي يختاره Haven، أو اختر اسمك.';

  @override
  String get onboardingCreateIdentityTitle => 'أنشئ هويتك';

  @override
  String get onboardingCreateIdentityCta => 'أنشئ هويتي';

  @override
  String get onboardingCreateIdentityLoading => 'جارٍ التجهيز…';

  @override
  String get onboardingFinishingSetup => 'جارٍ إكمال الإعداد…';

  @override
  String get onboardingFinishSetupError =>
      'تعذّر إكمال إعداد حسابك. يُرجى التحقّق من اتصالك وإعادة المحاولة.';

  @override
  String get onboardingFinishSetupClockError =>
      'تعذّر إكمال إعداد حسابك، لأنّ هناك مُرحِّلات ترفض الوقت المضبوط على هذا الهاتف. يُرجى تفعيل ضبط التاريخ والوقت تلقائيًا في إعدادات النظام، ثم إعادة المحاولة.';

  @override
  String get onboardingCreateIdentityImportPrompt => 'لديك مفتاح بالفعل؟';

  @override
  String get onboardingCreateIdentityImportLink => 'استورده بدلًا من ذلك';

  @override
  String get onboardingCreateIdentityError =>
      'حدث خطأ ما أثناء إنشاء هويتك. يُرجى إعادة المحاولة.';

  @override
  String get onboardingImportTitle => 'استورد مفتاحك الحالي';

  @override
  String get onboardingImportBody =>
      'الصق المفتاح السري الذي نسخته احتياطيًا من تطبيق آخر متوافق مع Haven.';

  @override
  String get onboardingImportHint => 'nsec1…';

  @override
  String get onboardingImportCta => 'استيراد';

  @override
  String get onboardingImportLoading => 'جارٍ الاستيراد…';

  @override
  String get onboardingImportInvalid =>
      'لا يبدو هذا مفتاحًا سريًا صالحًا. يُرجى التحقق وإعادة المحاولة.';

  @override
  String get onboardingImportError =>
      'تعذّر استيراد هذا المفتاح. يُرجى التحقق وإعادة المحاولة.';

  @override
  String get onboardingDisplayNameHint => 'مثال: أليكس';

  @override
  String get onboardingDisplayNameError =>
      'تعذّر حفظ هذا الاسم. يُرجى إعادة المحاولة.';

  @override
  String get onboardingPhotoNotSaved =>
      'تعذّر حفظ صورتك. يمكنك إضافتها لاحقًا من صفحة الهوية في الإعدادات.';

  @override
  String get onboardingAddPhotoOptional => 'إضافة صورة (اختياري)';

  @override
  String get commonCancel => 'إلغاء';

  @override
  String get commonOpenSettings => 'فتح الإعدادات';

  @override
  String get settingsTitle => 'الإعدادات';

  @override
  String get settingsIdentityTitle => 'الهوية';

  @override
  String get settingsRelaysTitle => 'المُرحِّلات';

  @override
  String get settingsLocationTitle => 'الموقع';

  @override
  String get settingsLocationSubtitleOn => 'المشاركة في الخلفية مفعّلة';

  @override
  String get settingsLocationSubtitleOff => 'فقط ما دام Haven مفتوحًا';

  @override
  String get settingsMapStyleTitle => 'نمط الخريطة';

  @override
  String get settingsAboutTitle => 'حول';

  @override
  String get diagnosticReportTitle => 'تقرير التشخيص';

  @override
  String get diagnosticReportIntro =>
      'ملخّص قصير لكيفية عمل المشاركة والدعوات والمُرحِّلات على هذا الجهاز، لإضافته إلى بلاغك عن خطأ. ويبقى التقرير نفسه باللغة الإنجليزية ليتمكّن فريق Haven من قراءته.';

  @override
  String get diagnosticReportPrivacy =>
      'لا يحتوي التقرير على أي أسماء أو مواقع أو مفاتيح تشفير أو عناوين مُرحِّلات. ولا يرسله Haven إلى أي مكان أبدًا — فأنت وحدك من يختار من يطّلع عليه.';

  @override
  String get diagnosticReportBuilding => 'جارٍ إعداد التقرير';

  @override
  String get diagnosticReportCopy => 'نسخ التقرير';

  @override
  String get diagnosticReportCopied => 'تم نسخ التقرير';

  @override
  String get settingsDebugOverlayTitle => 'تراكب سجلّ التصحيح';

  @override
  String get settingsDebugOverlaySubtitle => 'إظهار مخرجات السجلّ على الشاشة';

  @override
  String get relaySettingsTitle => 'المُرحِّلات';

  @override
  String get relaySettingsNoIdentityTitle => 'لا توجد هوية';

  @override
  String get relaySettingsNoIdentityMessage =>
      'أنشئ هوية أولًا لإدارة المُرحِّلات.';

  @override
  String get relaySettingsLoadIdentityError => 'تعذّر تحميل الهوية.';

  @override
  String get relaySettingsInboxTitle => 'مُرحِّلات صندوق الوارد';

  @override
  String get relaySettingsKeyPackageTitle => 'مُرحِّلات KeyPackage الخاصة بي';

  @override
  String get relaySettingsProfileTitle => 'مُرحِّلات ملفي الشخصي';

  @override
  String get relaySettingsProfileUnderflowTitle =>
      'البحث عن الملفات الشخصية متوقّف مؤقتًا';

  @override
  String get relaySettingsProfileUnderflowMessage =>
      'لم يتبقَّ عدد كافٍ من مُرحِّلات الملف الشخصي، لذا ستتوقّف أسماء الأعضاء وصورهم عن التحديث.';

  @override
  String get relaySettingsProfileUnderflowRestoreButton =>
      'استعادة مُرحِّلات الملف الشخصي الافتراضية';

  @override
  String get relaySettingsLoadRelaysError => 'تعذّر تحميل المُرحِّلات.';

  @override
  String get relaySettingsAddRelay => 'إضافة مُرحِّل';

  @override
  String get relaySettingsRestoreDefaults => 'استعادة الإعدادات الافتراضية';

  @override
  String get relaySettingsAddRelayError => 'تعذّرت إضافة المُرحِّل.';

  @override
  String get relaySettingsRemoveRelayError => 'تعذّرت إزالة المُرحِّل.';

  @override
  String get relaySettingsRestoreTitle => 'استعادة المُرحِّلات الافتراضية؟';

  @override
  String relaySettingsRestoreBody(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'ستُستبدَل المُرحِّلات الحالية ($countString) بإعدادات Haven الافتراضية. لا يمكن التراجع عن ذلك.',
      many:
          'سيُستبدَل المُرحِّل الحالي ($countString) بإعدادات Haven الافتراضية. لا يمكن التراجع عن ذلك.',
      few:
          'ستُستبدَل المُرحِّلات الحالية ($countString) بإعدادات Haven الافتراضية. لا يمكن التراجع عن ذلك.',
      two:
          'سيُستبدَل المُرحِّلان الحاليان بإعدادات Haven الافتراضية. لا يمكن التراجع عن ذلك.',
      one:
          'سيُستبدَل المُرحِّل الحالي بإعدادات Haven الافتراضية. لا يمكن التراجع عن ذلك.',
      zero:
          'سيُستبدَل المُرحِّل الحالي بإعدادات Haven الافتراضية. لا يمكن التراجع عن ذلك.',
    );
    return '$_temp0';
  }

  @override
  String get relaySettingsRestoreConfirm => 'استعادة';

  @override
  String get relaySettingsRestoreSuccess => 'تمت استعادة الإعدادات الافتراضية.';

  @override
  String get relaySettingsRestoreError =>
      'تعذّرت استعادة الإعدادات الافتراضية.';

  @override
  String relaySettingsRemoveTooltip(String url) {
    return 'إزالة $url';
  }

  @override
  String get relaySettingsStatusChecking => 'جارٍ الفحص';

  @override
  String relaySettingsKindLine(String kind, String status) {
    return '$kind: $status';
  }

  @override
  String get relaySettingsKindKeyPackage => 'KeyPackage';

  @override
  String get relaySettingsKindRelayList => 'قائمة المُرحِّلات';

  @override
  String get relaySettingsKindInboxList => 'قائمة صندوق الوارد';

  @override
  String get relaySettingsPresencePublished => 'تم النشر';

  @override
  String get relaySettingsPresenceMissing => 'لا يوجد';

  @override
  String get relaySettingsPresenceOutdated => 'إصدار قديم';

  @override
  String get relaySettingsLookupTitle => 'مُرحِّلات البحث';

  @override
  String get relaySettingsPublishingHeld =>
      'لن ينشر Haven إعدادات المُرحِّلات الخاصة بك ولا مفتاح الدعوة قبل تجاوز تنبيه إعدادات المُرحِّلات';

  @override
  String get relaySettingsStatusNotChecked => 'لم يُفحَص';

  @override
  String get relaySettingsPresencePublishing => 'جارٍ النشر…';

  @override
  String get relaySettingsPresenceRefused => 'رفض المُرحِّل';

  @override
  String get relaySettingsPresenceUnconfirmed => 'لم يؤكّد المُرحِّل';

  @override
  String get relaySettingsPresenceNoAnswer => 'تعذّر الفحص';

  @override
  String get relaySettingsPresenceHeld => 'النشر متوقّف مؤقتًا';

  @override
  String relaySettingsInfoTooltip(String section) {
    return 'حول $section';
  }

  @override
  String get relaySettingsInboxInfoWhat =>
      'عندما يدعوك أحد إلى دائرة، تُسلَّم الدعوة إلى هذه المُرحِّلات. والمُرحِّلات خوادم مستقلة تمرّر الرسائل. ويفحصها Haven بحثًا عن دعوات جديدة.';

  @override
  String get relaySettingsInboxInfoKeeps =>
      'يحفظ Haven هنا قائمة صندوق الوارد الخاصة بك، وهي ملاحظة علنية قصيرة تبيّن المُرحِّلات التي تمثّل صندوق الوارد لديك، ليعرف الناس أين يرسلون الدعوات. وتُرسَل نسخة منها أيضًا إلى مُرحِّلات البحث في أسفل هذه الصفحة. وتُختَم الدعوات بحيث لا يستطيع فتحها أحد سواك.';

  @override
  String get relaySettingsInboxInfoMissing =>
      'يبحث مستخدمو Haven عن قائمة صندوق الوارد الخاصة بك على مُرحِّلات البحث، وقد تبحث عنها تطبيقات أخرى على مُرحِّلاتك أنت، لذا يحتفظ Haven بنسخة منها على هذه وتلك. ويُظهر كل صف ما إذا كان لدى ذلك المُرحِّل الإصدار الحالي.';

  @override
  String get relaySettingsInboxInfoActions =>
      'يمكنك إضافة مُرحِّلات تحظى بثقتك، وإزالة ما لم يعد يلزمك منها. ولا يسمح لك Haven بإزالة آخر مُرحِّل في هذه القائمة. وكل مُرحِّل في هذه القائمة علني: يمكن لأي شخص رؤيته في قائمة صندوق الوارد الخاصة بك. وعند إزالة مُرحِّل، يطلب منه Haven حذف قائمتك القديمة.';

  @override
  String get relaySettingsInboxInfoTechnical =>
      'للمهتمّين بالتفاصيل التقنية: قائمة صندوق الوارد الخاصة بك حدث Nostr من النوع kind 10050، وتصل الدعوات في صورة أحداث مغلّفة كهدايا (gift wrap) من النوع kind 1059.';

  @override
  String get relaySettingsKeyPackageInfoWhat =>
      'لكي يضيفك من يدعوك إلى دائرة، يحتاج إلى مفتاح الدعوة الخاص بك، ويُسمّى KeyPackage. ويحفظه Haven على هذه المُرحِّلات ليتمكّن الآخرون من دعوتك ولو كان هاتفك مغلقًا.';

  @override
  String get relaySettingsKeyPackageInfoKeeps =>
      'يحفظ Haven هنا شيئين: KeyPackage الخاص بك، وقائمة المُرحِّلات الخاصة بك، وهي ملاحظة علنية قصيرة تبيّن المُرحِّلات التي تحمل KeyPackage الخاص بك. وتُرسَل نسخة من قائمة المُرحِّلات أيضًا إلى مُرحِّلات البحث. أما KeyPackage الخاص بك فلا يُرسَل إلا إلى المُرحِّلات الموجودة في هذه القائمة. وبعد استخدامه، يضع Haven مكانه واحدًا جديدًا، ويجدّده من حين إلى آخر.';

  @override
  String get relaySettingsKeyPackageInfoMissing =>
      'يُظهر كل صف ما إذا كان لدى ذلك المُرحِّل KeyPackage الحالي الخاص بك وقائمة المُرحِّلات الحالية. وإذا لم يكن لدى مُرحِّل KeyPackage الخاص بك، أو كان يحمل KeyPackage قديمًا استبدله Haven، فقد لا يتمكّن الذين يبحثون عنه هناك من دعوتك.';

  @override
  String get relaySettingsKeyPackageInfoActions =>
      'يمكنك إضافة مُرحِّلات أو إزالتها. ولا يسمح لك Haven بإزالة آخر مُرحِّل في هذه القائمة. وكل مُرحِّل في هذه القائمة علني: يمكن لأي شخص رؤيته في قائمة المُرحِّلات الخاصة بك. وعند إزالة مُرحِّل، يطلب منه Haven حذف قائمة المُرحِّلات القديمة الخاصة بك.';

  @override
  String get relaySettingsKeyPackageInfoTechnical =>
      'للمهتمّين بالتفاصيل التقنية: KeyPackage حدث Marmot من النوع kind 30443، وقائمة المُرحِّلات حدث NIP-65 من النوع kind 10002.';

  @override
  String get relaySettingsProfileInfoWhat =>
      'عند حفظ اسم أو صورة، يرسل Haven ملفك الشخصي العام إلى هذه المُرحِّلات. ويبحث Haven هنا أيضًا عن أسماء الأعضاء الآخرين وصورهم.';

  @override
  String get relaySettingsProfileInfoKeeps =>
      'يمكن لأي شخص الاطلاع على ملفك الشخصي على هذه المُرحِّلات. أما صورتك نفسها فتُخزَّن على خادم صور منفصل، ويحمل ملفك الشخصي عنوانها على الويب.';

  @override
  String get relaySettingsProfileInfoPrivacy =>
      'لا يرسل Haven ملفك الشخصي إلا إلى هذه المُرحِّلات، ويُبقيها منفصلة عن المُرحِّلات التي تحمل دعواتك. ولأن ملفك الشخصي علني، يمكن لتطبيقات أخرى نسخه إلى أماكن أخرى. ويحفظ Haven هذه القائمة على هاتفك ولا ينشرها أبدًا. وأي مُرحِّل هنا يحمل أيضًا حركة بيانات Haven الأخرى الخاصة بك يُميَّز بعلامة تحذير.';

  @override
  String get relaySettingsProfileInfoActions =>
      'يمكنك إضافة مُرحِّلات. ولا يمكن إزالة مُرحِّلات الملف الشخصي المدمجة في Haven، لأن Haven يعيد إضافتها دائمًا. ولا يعرض هذا القسم رمزًا لكل مُرحِّل؛ وتعرض صفحة الهوية الملف الشخصي الذي حفظته.';

  @override
  String get relaySettingsProfileInfoTechnical =>
      'للمهتمّين بالتفاصيل التقنية: ملفك الشخصي حدث Nostr من النوع kind 0، وتُخزَّن الصورة على خادم Blossom.';

  @override
  String get relaySettingsLookupInfoWhat =>
      'مُرحِّلات البحث مُرحِّلات علنية معروفة على نطاق واسع، تبحث فيها التطبيقات عن مُرحِّلات شخص ما حين لا تعرف سوى حسابه. وقد اختارها Haven، وهي نفسها لدى كل من يستخدم Haven. ويستخدمها Haven أيضًا للعثور على من تشملهم دعواتك.';

  @override
  String get relaySettingsLookupInfoKeeps =>
      'لكي يتمكّن من لا يعرف سوى حسابك من دعوتك مع ذلك، ينسخ Haven إلى هنا قائمة صندوق الوارد وقائمة المُرحِّلات الخاصتين بك، دون أي تغيير. وإذا ذكرت هاتان القائمتان مُرحِّلًا خاصًا، فإن اسمه يظهر هنا أيضًا. وفي هذا الدور، لا ينسخ Haven إلى هنا سوى هاتين القائمتين. وبعض مُرحِّلات البحث هي أيضًا من مُرحِّلات صندوق الوارد ومُرحِّلات KeyPackage الافتراضية في Haven؛ وما دامت في قوائمك، فإنها تحمل أيضًا ما تصفه تلك الأقسام.';

  @override
  String get relaySettingsLookupInfoMissing =>
      'يُظهر كل صف ما إذا كان لدى ذلك المُرحِّل الإصدار الحالي من القائمتين كلتيهما. وإذا خلا أحد مُرحِّلات البحث منهما أو كان يحمل إصدارات قديمة منهما، فقد لا يجدك من يبحثون هناك. وقد يظهر المُرحِّل نفسه في أكثر من قسم؛ إذ يعرض كل قسم ما يحتاج إليه ذلك الدور فقط.';

  @override
  String get relaySettingsLookupInfoActions =>
      'هذه القائمة مدمجة في Haven، لذا لا يمكنك تغييرها هنا. أما قائمة صندوق الوارد وقائمة KeyPackage أعلاه فالتحكّم فيهما بيدك.';

  @override
  String get relaySettingsLookupInfoTechnical =>
      'للمهتمّين بالتفاصيل التقنية: ينسخ Haven أحداثك من النوعين kind 10050 وkind 10002 إلى هذه المُرحِّلات؛ أما kind 30443 فلا يُرسَل إلا إلى مُرحِّلات KeyPackage الخاصة بك.';

  @override
  String get relaySettingsLegendTitle => 'ماذا تعني الرموز';

  @override
  String get relaySettingsLegendCurrent =>
      'تم النشر: لدى هذا المُرحِّل الإصدار الحالي.';

  @override
  String get relaySettingsLegendPublishing =>
      'جارٍ النشر: أرسل Haven العنصر وينتظر تأكيد المُرحِّل.';

  @override
  String get relaySettingsLegendChecking =>
      'جارٍ الفحص، أو لم يُفحَص بعد: يسأل Haven المُرحِّل عمّا لديه، أو لم يسأله بعد.';

  @override
  String get relaySettingsLegendNotOnRelay =>
      'ليس على هذا المُرحِّل بعد: إما أنه غير موجود، أو أنه إصدار قديم، أو أن المُرحِّل رفضه، أو أن المُرحِّل لم يؤكّده. ويمكنك الضغط على أي رمز لمعرفة السبب. ويُجري Haven الفحص في كل مرة يبدأ فيها. وما دام مفتوحًا، يفحص أيضًا KeyPackage الخاص بك كل 10 دقائق تقريبًا، وقوائمك كل 30 دقيقة تقريبًا. وإذا كان المُرحِّل لا يزال بحاجة إلى العنصر، يرسله Haven من جديد. وإذا رفض أحد المُرحِّلات KeyPackage الخاص بك أو لم يؤكّده، فقد ينتظر Haven مدة أطول قبل إرساله من جديد. ويستطيع Haven أيضًا إرسال KeyPackage الخاص بك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. وإذا ظل أحد مُرحِّلاتك يُظهر هذا الرمز، فيمكنك وضع مُرحِّل آخر مكانه.';

  @override
  String get relaySettingsLegendKeyPackageClock =>
      'إذا كانت ساعة هذا الهاتف متقدّمة عن الوقت الفعلي عند إنشاء KeyPackage الخاص بك، فقد لا يتمكّن الآخرون من دعوتك في البداية، حتى لو ظهر أنه تم نشر KeyPackage الخاص بك. وقد يحتاجون إلى الانتظار إلى أن يبلغ الوقت الفعلي ما كانت تشير إليه ساعة هذا الهاتف حينها.';

  @override
  String get relaySettingsLegendNoAnswer =>
      'تعذّر الفحص: لم يُجب المُرحِّل، ربما لانقطاع اتصالك بالإنترنت أو لتوقّف المُرحِّل عن العمل. ويعاود Haven سؤاله في فحصه التالي.';

  @override
  String get relaySettingsLegendHeld =>
      'النشر متوقّف مؤقتًا: لا ينشر Haven هذا العنصر في الوقت الحالي، وتوضّح ملاحظة في هذه الصفحة السبب.';

  @override
  String get relaySettingsHeldNoRelays =>
      'ليس لدى Haven مكان ينشر فيه أي قائمة أعلاه لا تحتوي على مُرحِّلات. ويمكنك استعادة الإعدادات الافتراضية في كل قائمة فارغة لنشرها من جديد.';

  @override
  String get relaySettingsHeldNotYetPublished =>
      'لم ينشر Haven بعدُ إحدى قوائم المُرحِّلات الخاصة بك، وسيفعل ذلك في فحصه التالي.';

  @override
  String relaySettingsCheckSettled(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'انتهى فحص المُرحِّلات. عدد المُرحِّلات التي لم يُتأكَّد من أنها محدَّثة: $count.',
      many:
          'انتهى فحص المُرحِّلات. عدد المُرحِّلات التي لم يُتأكَّد من أنها محدَّثة: $count.',
      few:
          'انتهى فحص المُرحِّلات. عدد المُرحِّلات التي لم يُتأكَّد من أنها محدَّثة: $count.',
      two: 'انتهى فحص المُرحِّلات. مُرحِّلان لم يُتأكَّد من أنهما محدَّثان.',
      one: 'انتهى فحص المُرحِّلات. مُرحِّل واحد لم يُتأكَّد من أنه محدَّث.',
      zero: 'انتهى فحص المُرحِّلات. كل شيء محدَّث.',
    );
    return '$_temp0';
  }

  @override
  String relaySettingsAddedRelayUpToDate(String relay) {
    return 'المُرحِّل $relay محدَّث.';
  }

  @override
  String relaySettingsAddedRelayNotUpToDate(String relay) {
    return 'لم يُتأكَّد من أن المُرحِّل $relay محدَّث. والسبب موضّح في صفّه.';
  }

  @override
  String get relaySettingsEmptyTitle => 'لا توجد مُرحِّلات مُهيّأة';

  @override
  String get relaySettingsEmptyMessage =>
      'تحتاج إلى مُرحِّل واحد على الأقل ليتمكّن الآخرون من الوصول إليك. اضغط أدناه لاستعادة إعدادات Haven الافتراضية.';

  @override
  String get relaySettingsProfileContaminationTooltip =>
      'يحمل أيضًا حركة بيانات Haven الأخرى';

  @override
  String relaySettingsProfileContaminationSemantics(String url) {
    return 'تحذير: $url يحمل أيضًا حركة بيانات Haven الأخرى الخاصة بك، لذا قد يتمكّن هذا المُرحِّل من ربط ملفك الشخصي بتلك الحركة';
  }

  @override
  String get relaySettingsInboxRefused =>
      'لم يسمح هذا المُرحِّل لتطبيق Haven بقراءة دعواتك. أزِله أو أضف مُرحِّلًا آخر.';

  @override
  String get relaySettingsInboxRefusedTooltip =>
      'لم يسمح لتطبيق Haven بقراءة الدعوات';

  @override
  String relaySettingsInboxRefusedSemantics(String url) {
    return 'تحذير: $url لم يسمح لتطبيق Haven بقراءة دعواتك';
  }

  @override
  String get relaySettingsInboxAllRefusedTitle =>
      'لم يسمح أي من مُرحِّلات صندوق الوارد لتطبيق Haven بقراءة دعواتك';

  @override
  String get relaySettingsInboxAllRefusedMessage =>
      'لن تصلك الدعوات المُرسَلة إليك حتى يسمح أحد مُرحِّلات صندوق الوارد لتطبيق Haven بقراءتها. استعِد الإعدادات الافتراضية أو أضف مُرحِّلًا آخر.';

  @override
  String get locationSettingsTitle => 'الموقع';

  @override
  String get locationSettingsDisabledSnack => 'تم تعطيل المشاركة في الخلفية';

  @override
  String get locationSettingsEnabledSnack => 'تم تفعيل المشاركة في الخلفية';

  @override
  String get locationSettingsNotificationDeniedSnack =>
      'تحتاج المشاركة في الخلفية إلى إشعار حتى يُبقيها Android قيد التشغيل. هي معطّلة الآن. فعّل الإشعارات لتطبيق Haven لتشغيلها.';

  @override
  String get locationSettingsBatteryOptSnack =>
      'مُفعّلة. قد يوقف تحسين البطارية المشاركة مؤقتًا على بعض الهواتف. استثنِ Haven من تحسين البطارية للحفاظ على موثوقيتها.';

  @override
  String get locationSettingsBatteryOptNote =>
      'لا يزال تحسين البطارية مُفعّلًا لتطبيق Haven. وبعض الهواتف تستخدمه لإيقاف المشاركة في الخلفية دون سابق إنذار. استثنِ Haven منه للحفاظ على موثوقية المشاركة.';

  @override
  String get locationSettingsAndroidBackgroundRestrictedNote =>
      'يقيّد Android استخدام Haven للبطارية في الخلفية، لذا قد تتوقف المشاركة وقد لا تعود من تلقاء نفسها. يمكنك تغيير ذلك من إعدادات تطبيق Haven، ضمن «البطارية».';

  @override
  String get locationSettingsIosBackgroundRefreshNote =>
      'ميزة «تحديث التطبيقات في الخلفية» متوقفة لتطبيق Haven، لذا قد لا يعيد iOS تشغيل Haven في الخلفية بعد إغلاقه.';

  @override
  String get locationSettingsIosLowPowerNote =>
      'وضع الطاقة المنخفضة مُفعّل. وهو يوقف «تحديث التطبيقات في الخلفية» مؤقتًا، لذا قد لا يعيد iOS تشغيل Haven في الخلفية إلى أن يُوقَف وضع الطاقة المنخفضة.';

  @override
  String get locationSettingsErrorSnack => 'حدث خطأ ما';

  @override
  String get locationSettingsIntro =>
      'يشارك Haven موقعك مع دوائرك كلما كان التطبيق مفتوحًا. وعند تفعيل هذا الخيار، تظل دوائرك ترى موقعك بينما يعمل Haven في الخلفية. وإزاحة Haven من مبدّل التطبيقات لا تُعطّل هذا الإعداد؛ فلا يعطّله إلا المفتاح أدناه.';

  @override
  String get locationSettingsIntroAndroid =>
      'تستمر المشاركة بعد إزاحة Haven من مبدّل التطبيقات. وبعد إعادة تشغيل الهاتف بصورة طبيعية أو تحديث Haven، تعود المشاركة من تلقاء نفسها إذا كان مسموحًا لتطبيق Haven باستخدام موقعك طوال الوقت (وعلى Android 10 أو الإصدارات الأقدم، إذا كان مسموحًا له باستخدام موقعك أصلًا). وإذا لم يكن مسموحًا له بذلك، أو إذا انطفأ الهاتف فجأةً أو تعطّل، تظل المشاركة متوقفة ويعرض Haven إشعارًا يمكن النقر عليه لاستئنافها. ولا يعرض Haven هذا الإشعار إلا مرة واحدة لكل سبب، لا في كل مرة. وإذا أُوقف Haven باستخدام «إيقاف» أو «فرض الإيقاف» في Android، تظل المشاركة متوقفة إلى حين فتحه.';

  @override
  String get locationSettingsIntroAndroidNoUpdateResume =>
      'تستمر المشاركة بعد إزاحة Haven من مبدّل التطبيقات. وبعد إعادة تشغيل الهاتف بصورة طبيعية، تعود المشاركة من تلقاء نفسها إذا كان مسموحًا لتطبيق Haven باستخدام موقعك طوال الوقت. وإذا لم يكن مسموحًا له بذلك، أو إذا جرى تحديث Haven، أو إذا انطفأ الهاتف فجأةً أو تعطّل، تظل المشاركة متوقفة ويعرض Haven إشعارًا يمكن النقر عليه لاستئنافها. ولا يعرض Haven هذا الإشعار إلا مرة واحدة لكل سبب، لا في كل مرة. وإذا أُوقف Haven باستخدام «إيقاف» أو «فرض الإيقاف» في Android، تظل المشاركة متوقفة إلى حين فتحه.';

  @override
  String get locationSettingsIntroIos =>
      'عند ضبط الموقع على «دائمًا»، يمكن أن تعود المشاركة من تلقاء نفسها بعد إغلاق Haven، حتى دون أي تنقّل؛ ويقرّر iOS توقيت ذلك، فهو غير مضمون. ويمكن أن يوقظ iOS تطبيق Haven بعد التنقّل بضع مئات من الأمتار، وكذلك حين يُجري تحديث التطبيقات في الخلفية. وإذا أُغلق Haven بإزاحته من مبدّل التطبيقات، فلا يزال بإمكان المشاركة أن تعود من تلقاء نفسها، لكن iOS ينتظر عادةً إلى ما بعد التنقّل بضع مئات من الأمتار. وبعد إعادة تشغيل الهاتف، لا يحدث هذا إلا بعد فتح قفله أيضًا. ومع «أثناء استخدام التطبيق»، تتوقف المشاركة عند إغلاق Haven وتعود عند فتحه.';

  @override
  String get locationSettingsToggleTitle => 'المشاركة في الخلفية';

  @override
  String get locationSettingsToggleSubtitle =>
      'استمرار المشاركة ما دام Haven يعمل في الخلفية';

  @override
  String get locationSettingsIosLimitedNote =>
      'تظل المشاركة تعمل في الخلفية بإذنك الحالي، ويعرض iOS خلال ذلك شريط الموقع الأزرق في أعلى الشاشة. وإذا أُغلق Haven، تتوقف المشاركة إلى حين فتحه من جديد. وباختيار «دائمًا» لتطبيق Haven في الإعدادات، يمكن للمشاركة أن تعود من تلقاء نفسها بعد إغلاق Haven، حتى دون أي تنقّل؛ ويقرّر iOS توقيت ذلك. ومع «دائمًا»، قد يعرض iOS سهم الموقع في شريط الحالة بدلًا من ذلك الشريط.';

  @override
  String get locationSettingsResumeConsentNote =>
      'المشاركة في الخلفية مفعّلة. وإذا توقفت، عند إعادة تشغيل الهاتف مثلًا، فلن يعيد Haven تشغيلها من تلقاء نفسه إلى حين الموافقة على بيان المشاركة في الخلفية المحدَّث.';

  @override
  String get locationSettingsResumeConsentAction => 'مراجعة البيان';

  @override
  String locationSettingsAndroidAllTimeNote(String optionLabel) {
    return 'إذن الموقع لتطبيق Haven ليس مضبوطًا على «$optionLabel»، لذا لن تعود المشاركة من تلقاء نفسها بعد إعادة تشغيل الهاتف أو تحديث Haven. وعندها تظل متوقفة إلى حين فتح Haven. ولا يرسل Haven إشعارًا للتذكير بذلك إلا في المرة الأولى.';
  }

  @override
  String get locationSettingsAndroidAllTimeAction => 'تغيير الإذن';

  @override
  String get locationBackgroundAllTimeOptionFallback => 'السماح طوال الوقت';

  @override
  String get locationSettingsAndroidHeader => 'إعدادات النظام للموثوقية';

  @override
  String get locationSettingsAndroidNotification =>
      'يحتاج Haven إلى إشعار دائم حتى يُبقي Android خدمة الخلفية نشطة. إن رفضت إذن الإشعارات، فافتح الإعدادات واسمح بالإشعارات لتطبيق Haven.';

  @override
  String get locationSettingsAndroidBattery =>
      'لضمان موثوقية المشاركة في الخلفية، يُستحسن أيضًا استثناء Haven من تحسين البطارية عبر: الإعدادات ← التطبيقات ← Haven ← البطارية ← الاستخدام غير المحدّد بقيود.';

  @override
  String get locationSettingsAndroidVendors =>
      'على أجهزة Samsung، أزِل Haven من \"التطبيقات النائمة\" (Device care ← Battery ← Background usage limits). على Xiaomi، فعّل Autostart لتطبيق Haven.';

  @override
  String get locationSettingsIosGuidance =>
      'ما دامت المشاركة في الخلفية مفعّلة، يحتفظ Haven بجلسة موقع كي تظل دوائرك تراك.';

  @override
  String get locationSettingsIosIndicatorArrow =>
      'يعرض iOS سهم الموقع الخاص به في شريط الحالة أثناء استخدام Haven لموقعك، ويُبقي السهم نفسه بجوار Haven في «خدمات الموقع» مدةً بعد ذلك.';

  @override
  String get locationSettingsIosIndicatorBar =>
      'بإذن «دائمًا» الذي منحته، يعرض iOS شريط الموقع الأزرق الخاص به في أعلى الشاشة أثناء استخدام Haven لموقعك.';

  @override
  String get locationDisclosureTitle => 'مشاركة موقعك';

  @override
  String get locationDisclosureWhy =>
      'يعرض Haven موقعك المباشر لأفراد الدوائر التي تختارها، ويعرض لك مواقعهم على الخريطة. ولهذا يحتاج Haven إلى إذن لاستخدام الموقع الدقيق لجهازك.';

  @override
  String get locationDisclosureHow =>
      'موقعك مشفَّر تشفيرًا تامًّا بين الطرفين على جهازك، فلا يستطيع قراءته سوى أعضاء الدوائر التي تختارها، لا Haven. ولا يشغّل Haven خوادم خاصة به: تمر تحديثاتك المشفَّرة عبر مُرحِّلات مستقلة يديرها أشخاص آخرون، وهي ترى عنوانك على الشبكة لكنها لا ترى أبدًا أين أنت. ولرسم الخريطة يطلب Haven من Stadia Maps المناطق المحيطة بك وبدائرتك، فتعرف Stadia Maps تقريبًا أين تقع تلك المناطق، لكنها لا تعرف اسمك ولا مفتاحك ولا مَن في دوائرك. وتقول Stadia Maps إنها لا تبيع المعلومات الشخصية ولا تتاجر بها، ولا تضع أي ملفات تعريف ارتباط على جهازك، وتحتفظ بسجلات خوادمها نحو أسبوعين — وهذه سياستها هي، ولا يستطيع Haven فرضها.';

  @override
  String get locationDisclosureSharing =>
      'ما دام Haven مفتوحًا وأنت في دائرة، يُرسَل موقعك تلقائيًا كل بضع دقائق. ولا يوجد إيقاف مؤقت. وللتوقف عن المشاركة مع دائرة، غادرها.';

  @override
  String get locationDisclosureBackgroundAndroid =>
      'يستخدم هذا التطبيق بيانات الموقع لتمكين المشاركة مع دوائرك حتى عندما يكون التطبيق مغلقًا أو غير قيد الاستخدام.';

  @override
  String get locationDisclosureBackgroundIos =>
      'يستخدم هذا التطبيق بيانات الموقع لتمكين المشاركة مع دوائرك حتى عندما يعمل Haven في الخلفية وليس قيد الاستخدام. وإذا كان الموقع مضبوطًا على «دائمًا»، يمكن أن تعود المشاركة من تلقاء نفسها بعد إغلاق Haven، حتى دون أي تنقّل؛ ويقرّر iOS توقيت ذلك، فهو غير مضمون. ويمكن أن يوقظ iOS تطبيق Haven بعد التنقّل بضع مئات من الأمتار، وكذلك حين يُجري تحديث التطبيقات في الخلفية. وإذا أُغلق Haven بإزاحته من مبدّل التطبيقات، فلا يزال بإمكان المشاركة أن تعود من تلقاء نفسها، لكن iOS ينتظر عادةً إلى ما بعد التنقّل بضع مئات من الأمتار. وبعد إعادة التشغيل، لا يحدث هذا إلا بعد فتح قفل الهاتف أيضًا. ومع «أثناء استخدام التطبيق»، تتوقف المشاركة عند إغلاق Haven وتبقى متوقفة إلى حين فتحه من جديد.';

  @override
  String get locationDisclosureManage =>
      'يمكنك إيقاف المشاركة في الخلفية في أي وقت من الإعدادات ← الموقع.';

  @override
  String get locationDisclosureAgree => 'أوافق';

  @override
  String get locationDisclosureNotNow => 'ليس الآن';

  @override
  String get locationDisclosureUpdateLead =>
      'تغيّرت المشاركة في الخلفية منذ تفعيلها، إذ صار بإمكان Haven الآن استئناف المشاركة من تلقاء نفسه بعد أن تتوقف، كما يحدث عند إعادة تشغيل الهاتف مثلًا، وذلك في الحالات الموضّحة أدناه. وعند اختيار «ليس الآن»، تظل المشاركة في الخلفية تعمل كما كانت، لكنها إذا توقفت تبقى متوقفة إلى حين فتح Haven.';

  @override
  String locationBackgroundAllTimeStep(String optionLabel) {
    return 'بعد ذلك، في الشاشة التي يفتحها Android، يُرجى ضبط إذن الموقع لتطبيق Haven على «$optionLabel» كي يتسنّى للمشاركة أن تعود من تلقاء نفسها بعد إعادة تشغيل الهاتف، وكذلك بعد تحديث Haven على Android 14 أو الإصدارات الأحدث. ومن دون ذلك، تظل المشاركة تعمل إلى حين إعادة تشغيل الهاتف أو تحديث Haven، ثم تبقى متوقفة حتى يُفتح Haven.';
  }

  @override
  String get fgsNotificationSharing =>
      'يُرسل Haven تحديثات الموقع والدوائر ويستقبلها';

  @override
  String get androidResumeNoticeTitle => 'توقّفت مشاركة الموقع';

  @override
  String get androidResumeNoticeBody =>
      'يمكنك النقر لفتح Haven واستئناف مشاركة موقعك مع دوائرك.';

  @override
  String get androidResumeNoticeChannelName => 'تذكيرات المشاركة';

  @override
  String get fgsNotificationPaused =>
      'تطبيق Haven متوقّف مؤقتًا — افتحه لاستئناف المشاركة';

  @override
  String get fgsNotificationOpen => 'تطبيق Haven مفتوح';

  @override
  String get fgsChannelName => 'مشاركة الموقع';

  @override
  String get fgsChannelDescription =>
      'يتيح هذا الإشعار لتطبيق Haven أن يواصل مشاركة موقعك المشفّر في الخلفية.';

  @override
  String get mapStyleTitle => 'نمط الخريطة';

  @override
  String get mapStyleMinimalTitle => 'بسيط';

  @override
  String get mapStyleMinimalSubtitle =>
      'لوحة هادئة قليلة التفاصيل تتبع سمتك الفاتحة أو الداكنة';

  @override
  String get mapStyleDetailedTitle => 'مفصّل';

  @override
  String get mapStyleDetailedSubtitle => 'شوارع وعلامات وأماكن بألوان كاملة';

  @override
  String get mapStyleOutdoorsTitle => 'في الهواء الطلق';

  @override
  String get mapStyleOutdoorsSubtitle => 'تضاريس مظلّلة مع مسارات وحدائق';

  @override
  String get mapStylePreviewHeader => 'معاينة';

  @override
  String get mapStylePreviewCity => 'مدينة';

  @override
  String get mapStylePreviewNature => 'طبيعة';

  @override
  String mapStylePreviewSemantics(String scene, String style) {
    return 'معاينة الخريطة ($scene): $style';
  }

  @override
  String get aboutTitle => 'حول';

  @override
  String get aboutHeroName => 'Haven';

  @override
  String get aboutHeroTagline => 'مشاركة موقع خاصة ومقاوِمة للرقابة.';

  @override
  String get aboutLicensesTitle => 'تراخيص المصدر المفتوح';

  @override
  String get aboutLicensesLegalese => '© 2026 Haven · MIT License';

  @override
  String get aboutReportMapIssue => 'الإبلاغ عن مشكلة في الخريطة';

  @override
  String get aboutSupportOsm => 'دعم OpenStreetMap';

  @override
  String get aboutMapAttribution =>
      '© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\nMap data licensed under ODbL';

  @override
  String get aboutLinkOpenError => 'تعذّر فتح الرابط';

  @override
  String get aboutFooterLicense => 'مُرخَّص بموجب MIT License';

  @override
  String aboutFooterVersion(String version) {
    return 'الإصدار $version';
  }

  @override
  String get relaySettingsBackendCaption =>
      'لا يملك Haven خادمًا خاصًا به. تمرّ تحديثاتك المشفّرة عبر خوادم مستقلة تُسمّى مُرحِّلات، وهي لا تستطيع قراءة موقعك ولا رسائلك.';

  @override
  String get commonClearAll => 'مسح الكل';

  @override
  String commonMemberCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString عضو',
      many: '$countString عضوًا',
      few: '$countString أعضاء',
      two: 'عضوان',
      one: 'عضو واحد',
      zero: 'لا أعضاء',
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
  String get circlesTitle => 'الدوائر';

  @override
  String get circlesRefreshTooltip => 'تحديث الدوائر';

  @override
  String get circlesRequiresIdentity =>
      'يتطلّب إنشاء الدائرة إعداد الهوية أولًا';

  @override
  String get circlesCreateCta => 'إنشاء دائرة';

  @override
  String get circlesYourCircles => 'دوائرك';

  @override
  String get circlesEmptyTitle => 'لا توجد دوائر بعدُ';

  @override
  String get circlesEmptyMessage =>
      'أنشئ دائرة لتبدأ مشاركة موقعك مع الأصدقاء والعائلة الموثوقين.';

  @override
  String get circlesSheetEmptyMessage =>
      'أنشئ دائرة لتبدأ مشاركة موقعك مع جهات اتصال موثوقة.';

  @override
  String get circlesLoadError => 'تعذّر تحميل الدوائر';

  @override
  String get circlesSelectToView => 'اختر دائرة لعرض الأعضاء';

  @override
  String get circlesNoMembers => 'لا أعضاء في هذه الدائرة';

  @override
  String get createCircleTitle => 'إضافة أعضاء';

  @override
  String createCircleSelectedCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'المُحدَّد ($countString)';
  }

  @override
  String get createCircleEmptyTitle => 'أضف أعضاء الدائرة';

  @override
  String get createCircleEmptyMessage =>
      'ابحث بالمفتاح العام أو امسح رمز QR الخاص بهم لإضافة الأعضاء.';

  @override
  String get createCircleNoValidMembers => 'لا أعضاء صالحون للدعوة';

  @override
  String get createCircleNoIdInQr => 'لم يُعثَر على مفتاح عام صالح في رمز QR';

  @override
  String get memberLookupNotFound =>
      'لم يُعثَر بعدُ على حساب Haven لهذا المفتاح العام. إن كان الحساب قد أُنشئ للتوّ، فيُرجى إعادة المحاولة بعد دقيقة.';

  @override
  String get memberLookupIncomplete =>
      'تعذّر إكمال فحص هذا المفتاح العام. يُرجى التحقّق من اتصالك وإعادة المحاولة.';

  @override
  String get createCircleSomethingWentWrong => 'حدث خطأ ما';

  @override
  String get nameCircleTitle => 'سمِّ دائرتك';

  @override
  String nameCircleMembersToInvite(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'ستُرسَل دعوة إلى $countString عضو',
      many: 'ستُرسَل دعوة إلى $countString عضوًا',
      few: 'ستُرسَل دعوة إلى $countString أعضاء',
      two: 'ستُرسَل دعوة إلى عضوين',
      one: 'ستُرسَل دعوة إلى عضو واحد',
      zero: 'لن يُدعى أحد',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleNameLabel => 'اسم الدائرة';

  @override
  String get nameCircleNameHint => 'مثل: العائلة، الأصدقاء المقرّبون';

  @override
  String get nameCircleNameEmptyError => 'يُرجى إدخال اسم للدائرة';

  @override
  String get nameCircleNameTooLongError => 'يجب ألّا يتجاوز الاسم 50 حرفًا';

  @override
  String get nameCircleSharingInfo =>
      'يستطيع كل فرد في هذه الدائرة رؤية موقع الآخرين واسمهم العلني وصورتهم. اسمك وصورتك علنيّان على شبكة Nostr، وليسا خاصَّين بهذه الدائرة. وتبقى هذه الدائرة منفصلة عن أي دوائر أخرى أنت فيها، فلا يستطيع أعضاؤها رؤية دوائرك الأخرى أو من فيها.';

  @override
  String get nameCircleCreateCta => 'إنشاء دائرة';

  @override
  String get nameCircleStageCreatingGroup => 'جارٍ إنشاء مجموعة آمنة...';

  @override
  String get nameCircleStageComplete => 'تم!';

  @override
  String nameCircleProgressSemantics(String stage) {
    return 'تقدّم الإنشاء: $stage';
  }

  @override
  String nameCirclePercentComplete(int percent) {
    final intl.NumberFormat percentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String percentString = percentNumberFormat.format(percent);

    return 'اكتمل $percentString بالمئة';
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
          'تم إنشاء الدائرة \"$name\". عدد الدعوات المُرسَلة حتى الآن: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      many:
          'تم إنشاء الدائرة \"$name\". عدد الدعوات المُرسَلة حتى الآن: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      few:
          'تم إنشاء الدائرة \"$name\". عدد الدعوات المُرسَلة حتى الآن: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      two:
          'تم إنشاء الدائرة \"$name\". عدد الدعوات المُرسَلة حتى الآن: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      one:
          'تم إنشاء الدائرة \"$name\". عدد الدعوات المُرسَلة حتى الآن: $sentString من $totalString. ويواصل Haven إرسال الدعوة لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. وإن لم ينضمّ الشخص المدعوّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      zero:
          'تم إنشاء الدائرة \"$name\". عدد الدعوات المُرسَلة حتى الآن: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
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
      other: 'تم إنشاء الدائرة \"$name\"! أُرسلت $countString دعوة.',
      many: 'تم إنشاء الدائرة \"$name\"! أُرسلت $countString دعوة.',
      few: 'تم إنشاء الدائرة \"$name\"! أُرسلت $countString دعوات.',
      two: 'تم إنشاء الدائرة \"$name\"! أُرسلت دعوتان.',
      one: 'تم إنشاء الدائرة \"$name\"! أُرسلت دعوة واحدة.',
      zero: 'تم إنشاء الدائرة \"$name\"! لم تُرسَل دعوات.',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleIdentityError =>
      'خطأ في الهوية. يُرجى التحقق من إعداد هويتك.';

  @override
  String get nameCircleCreateError =>
      'تعذّر إنشاء الدائرة. يُرجى إعادة المحاولة.';

  @override
  String nameCircleRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'الحدّ الأقصى لعدد دوائرك في وقت واحد هو $limitString. ويجب مغادرة إحدى دوائرك لإفساح المجال لدائرة جديدة.';
  }

  @override
  String get circleCreateRefusedNoLocationRelay =>
      'لا يستطيع Haven إنشاء هذه الدائرة، فكل المُرحِّلات التي يستخدمها للدوائر موجودة في قوائم مُرحِّلاتك الخاصة أو كانت فيها من قبل، ولذلك لا يصلح أيٌّ منها لنقلها.';

  @override
  String get circleCreateRefusedCircleFull =>
      'لا يمكن بدء دائرة جديدة مع كل من اخترتهم. لم يُرسَل أي شيء، ولم تُنشأ أي دائرة. وقد يفيد البدء بعدد أقل من الأشخاص.';

  @override
  String get circleCreateRefusedCircleFullOne =>
      'لا يمكن بدء دائرة جديدة مع هذا الشخص. لم يُرسَل أي شيء، ولم تُنشأ أي دائرة.';

  @override
  String addMemberTitle(String circleName) {
    return 'إضافة إلى $circleName';
  }

  @override
  String get addMemberInfo =>
      'بمجرّد قبولهم، سيرون مواقع الجميع من تلك اللحظة فصاعدًا، ولن يروا أبدًا أي شيء أُرسِل قبل انضمامهم. وسيرون أيضًا المفاتيح العامة لكل من هم في هذه الدائرة بالفعل.';

  @override
  String get addMemberAlreadyInCircle => 'العضو موجود في هذه الدائرة بالفعل';

  @override
  String addMemberSendInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'إرسال الدعوات',
      many: 'إرسال الدعوات',
      few: 'إرسال الدعوات',
      two: 'إرسال دعوتين',
      one: 'إرسال دعوة',
      zero: 'إرسال دعوة',
    );
    return '$_temp0';
  }

  @override
  String addMemberSendingInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'جارٍ إرسال الدعوات...',
      many: 'جارٍ إرسال الدعوات...',
      few: 'جارٍ إرسال الدعوات...',
      two: 'جارٍ إرسال الدعوتين...',
      one: 'جارٍ إرسال الدعوة...',
      zero: 'جارٍ إرسال الدعوة...',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentToCircle(int count, String circleName) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'أُرسلت الدعوات إلى $circleName',
      many: 'أُرسلت الدعوات إلى $circleName',
      few: 'أُرسلت الدعوات إلى $circleName',
      two: 'أُرسلت الدعوتان إلى $circleName',
      one: 'أُرسلت الدعوة إلى $circleName',
      zero: 'أُرسلت الدعوة إلى $circleName',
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
          'عدد الدعوات المُرسَلة حتى الآن للانضمام إلى $circleName: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      many:
          'عدد الدعوات المُرسَلة حتى الآن للانضمام إلى $circleName: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      few:
          'عدد الدعوات المُرسَلة حتى الآن للانضمام إلى $circleName: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      two:
          'عدد الدعوات المُرسَلة حتى الآن للانضمام إلى $circleName: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      one:
          'عدد الدعوات المُرسَلة حتى الآن للانضمام إلى $circleName: $sentString من $totalString. ويواصل Haven إرسال الدعوة لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. وإن لم ينضمّ الشخص المدعوّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
      zero:
          'عدد الدعوات المُرسَلة حتى الآن للانضمام إلى $circleName: $sentString من $totalString. ويواصل Haven إرسال ما تبقّى منها لمدة تصل إلى أربعة أيام، ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. ومَن لم ينضمّ خلال هذه المدة، فيُرجى إزالته ثم إضافته من جديد.',
    );
    return '$_temp0';
  }

  @override
  String addMemberReinviteNeeded(String circleName) {
    return 'لا يستطيع Haven إرسال الدعوة للانضمام إلى $circleName. يُرجى إزالة ذلك الشخص ثم إضافته من جديد.';
  }

  @override
  String get memberCannotReceiveInvitations =>
      'لا يستطيع Haven دعوة جميع من اخترتهم، لأنه لم يعثر على وجهة يُرسل إليها دعوةً واحدة على الأقل من دعواتهم. يُرجى الطلب ممن اخترتهم أن يتحقّقوا من أنّ تطبيقاتهم تستطيع استقبال الدعوات، ثم إعادة المحاولة.';

  @override
  String get addMemberCircleFull =>
      'لا تتّسع هذه الدائرة لهذا الشخص، لذا لم يُضَف أحد.';

  @override
  String get addMemberCircleFullSeveral =>
      'لا تتّسع هذه الدائرة لكل من اخترتهم، لذا لم يُضَف أحد. وقد تتّسع لعدد أقل من الأشخاص.';

  @override
  String get missedInvitationsShowWho => 'عرض الأشخاص';

  @override
  String missedInvitationsTitle(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'لم تُرسَل الدعوات',
      many: 'لم تُرسَل الدعوات',
      few: 'لم تُرسَل الدعوات',
      two: 'لم تُرسَل الدعوتان',
      one: 'لم تُرسَل الدعوة',
      zero: 'لم تُرسَل الدعوات',
    );
    return '$_temp0';
  }

  @override
  String get addMemberError => 'تعذّرت إضافة العضو. يُرجى إعادة المحاولة.';

  @override
  String get qrScannerTitle => 'مسح رمز QR';

  @override
  String get qrScannerToggleFlash => 'تبديل الفلاش';

  @override
  String get qrScannerSwitchCamera => 'تبديل الكاميرا';

  @override
  String get qrScannerInstruction => 'ضع رمز QR داخل الإطار';

  @override
  String get qrScannerScanning => 'جارٍ المسح...';

  @override
  String get qrScannerCameraDenied =>
      'يحتاج Haven إلى إذن الوصول إلى الكاميرا لمسح رمز QR. يمكنك السماح بذلك من الإعدادات.';

  @override
  String get qrScannerCameraUnavailable => 'الكاميرا غير متاحة حاليًا.';

  @override
  String get circleMemberNoRecentLocation => 'لا موقع حديث';

  @override
  String get circleMemberRemoveTooltip => 'إزالة من الدائرة';

  @override
  String circleMemberRemoveDialogTitle(String name) {
    return 'إزالة $name؟';
  }

  @override
  String get circleMemberRemoveDialogBody =>
      'لا يعود هذا الشخص قادرًا على قراءة أي شيء جديد في هذه الدائرة بمجرّد أن يلحق بقية أعضاء الدائرة بهذا التغيير، وهو ما يحدث عادةً في غضون دقائق قليلة، ويطول أكثر مع من كان غير متصل بالإنترنت حينها. ويبقى ما وصله من قبل على هاتفه. وللتراجع عن هذا، ستحتاج إلى دعوته من جديد.';

  @override
  String get circleMemberRemoveConfirm => 'إزالة';

  @override
  String circleMemberRemoveInProgress(String name) {
    return 'جارٍ إزالة $name…';
  }

  @override
  String circleMemberRemoveSuccess(String name) {
    return 'تمت إزالة $name من الدائرة';
  }

  @override
  String circleMemberRemoveError(String name) {
    return 'تعذّرت إزالة $name. لم يتغيّر شيء — تحقّق من اتصالك وحاول مرة أخرى.';
  }

  @override
  String circleMemberRemoveAwaitingAnnouncement(String name) {
    return 'لا تزال إزالة $name جارية: بانتظار المُرحِّلات. وإلى أن تكتمل، لا يُشارَك أي شيء مع هذه الدائرة.';
  }

  @override
  String get circleMemberAdmin => 'مشرف';

  @override
  String get circleMemberHintNoLocation => 'لا موقع متاح';

  @override
  String get circleMemberHintMember => 'عضو';

  @override
  String get circleMemberHintTapToCenter => 'اضغط لتوسيط الخريطة على موقعه';

  @override
  String get pendingMemberRetryTooltip => 'إعادة محاولة التحقق';

  @override
  String get pendingMemberRemoveTooltip => 'إزالة من القائمة';

  @override
  String get pendingMemberValidating => 'جارٍ التحقق';

  @override
  String get pendingMemberValid => 'صالح';

  @override
  String get pendingMemberWarning => 'تحذير';

  @override
  String get pendingMemberCheckingAvailability => 'جارٍ التحقق من التوفّر...';

  @override
  String get pendingMemberReadyToInvite => 'جاهز للدعوة';

  @override
  String get pendingMemberNeedsUpdate => 'بحاجة إلى تحديث Haven أو فتحه';

  @override
  String get memberKeyPackageStale =>
      'لا يستطيع Haven دعوة هذا الشخص الآن. اطلب منه فتح Haven، ثم أعد المحاولة.';

  @override
  String get memberSearchHint => 'أدخل المفتاح العام...';

  @override
  String get memberSearchPasteTooltip => 'لصق من الحافظة';

  @override
  String get memberSearchAddTooltip => 'إضافة عضو';

  @override
  String get memberSearchScanTooltip => 'مسح رمز QR';

  @override
  String get memberSearchHelper =>
      'اطلب من جهات اتصالك مفتاحهم العام أو رمز QR الخاص بهم';

  @override
  String get memberSearchNoValidId => 'لم يُعثَر على مفتاح عام صالح';

  @override
  String get memberSearchAlreadyAdded => 'العضو مُضاف بالفعل';

  @override
  String get memberPickerSectionRoster => 'أعضاء دوائرك';

  @override
  String get memberPickerTierRoster => 'مِن أعضاء دوائرك';

  @override
  String get memberPickerNoMatches => 'لا نتائج مطابقة في دوائرك';

  @override
  String get memberPickerLoading => 'جارٍ تجهيز قائمة الأشخاص في دوائرك';

  @override
  String get memberPickerDirectoryUnavailable =>
      'تعذّر الآن تحميل قائمة الأشخاص في دوائرك';

  @override
  String memberPickerMatchesAnnouncement(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'النتائج المطابقة: $countString';
  }

  @override
  String get memberPickerReasonSelf => 'هذا مفتاحك العام أنت';

  @override
  String get memberPickerReadPublicKey => 'نطق المفتاح العام';

  @override
  String get memberPickerSectionRecent => 'أشخاص كانوا في دوائرك مؤخّرًا';

  @override
  String get memberPickerTierRecent => 'مِن الذين كانوا في دوائرك مؤخّرًا';

  @override
  String get memberPickerNicknameNote =>
      'اسمك المستعار لهذا الشخص، لا اسمه العلني';

  @override
  String memberPickerCollisionCircleLabel(String circleName) {
    return 'الدائرة: $circleName';
  }

  @override
  String get memberPickerStrangerLookingUp =>
      'جارٍ البحث عن الملف الشخصي المنشور…';

  @override
  String get memberPickerStrangerNotFound => 'لم يُعثَر على اسم منشور';

  @override
  String memberPickerStrangerFoundAnnouncement(String name) {
    return 'الاسم المنشور: $name';
  }

  @override
  String selectedMembersMore(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '+$countString آخرون';
  }

  @override
  String get invitationCardHeading => 'دعوة إلى دائرة';

  @override
  String invitationCardSemantics(String inviter) {
    return 'دعوة للانضمام إلى دائرة، أرسلها $inviter';
  }

  @override
  String invitationCardInvitedBySemantics(String inviter) {
    return 'بدعوة من المفتاح العام $inviter';
  }

  @override
  String invitationCardInvitedBy(String inviter) {
    return 'بدعوة من: $inviter';
  }

  @override
  String get invitationCardNicknameNote =>
      'اسمك المستعار لهذا الشخص، لا اسمه العلني';

  @override
  String get invitationCardJustNow => 'الآن للتو';

  @override
  String invitationCardDaysAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'قبل ${countString}d';
  }

  @override
  String invitationCardHoursAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'قبل ${countString}h';
  }

  @override
  String invitationCardMinutesAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'قبل ${countString}m';
  }

  @override
  String get invitationCardDecline => 'رفض';

  @override
  String get invitationCardAccept => 'قبول';

  @override
  String get invitationAcceptedSnack => 'قُبلت الدعوة';

  @override
  String get invitationDeclinedSnack => 'رُفضت الدعوة';

  @override
  String get invitationAcceptError =>
      'تعذّر قبول الدعوة. يُرجى إعادة المحاولة.';

  @override
  String invitationNeedsNewInviteError(String name) {
    return 'لم يعد بالإمكان استخدام هذه الدعوة. اطلب من $name تحديث Haven إن لزم الأمر، ثم إرسال دعوة جديدة إليك.';
  }

  @override
  String get rejoinDialogTitle => 'الانضمام إلى هذه الدائرة مجددًا؟';

  @override
  String rejoinDialogBody(String inviterName, String circleName) {
    return 'وصلتك دعوة من $inviterName إلى «$circleName»، وهي دائرة موجودة بالفعل على هذا الهاتف. قد يحدث هذا إذا أُزيلت عضويتك منها ثم دُعيت إليها مجددًا. والانضمام مجددًا يستبدل نسخة هذا الهاتف من الدائرة. أمّا «رفض» فيُنهي هذه الدعوة نهائيًا، وأمّا «إلغاء» فيُبقيها لوقت لاحق.';
  }

  @override
  String rejoinDialogBodyUnnamed(String circleName) {
    return 'وصلتك دعوة إلى «$circleName»، وهي دائرة موجودة بالفعل على هذا الهاتف. قد يحدث هذا إذا أُزيلت عضويتك منها ثم دُعيت إليها مجددًا. والانضمام مجددًا يستبدل نسخة هذا الهاتف من الدائرة. أمّا «رفض» فيُنهي هذه الدعوة نهائيًا، وأمّا «إلغاء» فيُبقيها لوقت لاحق.';
  }

  @override
  String get rejoinDialogConfirm => 'الانضمام مجددًا';

  @override
  String invitationRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'الحدّ الأقصى لعدد دوائرك في وقت واحد هو $limitString. وتبقى هذه الدعوة في انتظارك، فيمكنك قبولها بعد مغادرة إحدى دوائرك.';
  }

  @override
  String get invitationOwnChangeUnresolvedError =>
      'لا يمكن قبول هذه الدعوة بعد. فهناك تغييرٌ أجراه هذا الهاتف في الدائرة، وما زال بانتظار أن يؤكّده أحد المُرحِّلات. وتبقى هذه الدعوة في انتظارك، ويمكنك قبولها لاحقًا.';

  @override
  String get invitationDeclineError =>
      'تعذّر رفض الدعوة. يُرجى إعادة المحاولة.';

  @override
  String get circleSelectorLabel => 'مُحدِّد الدائرة';

  @override
  String get circleSelectorPlaceholder => 'اختر دائرة';

  @override
  String get circleSelectorNewCircle => 'دائرة جديدة';

  @override
  String get circleSelectorLoadError => 'تعذّر تحميل الدوائر';

  @override
  String get circleSelectorStillLoading => 'ما زال التحميل جاريًا…';

  @override
  String get circleSelectorExpandedAnnouncement => 'قائمة الدوائر مفتوحة';

  @override
  String get circleSelectorCollapsedAnnouncement => 'قائمة الدوائر مطوية';

  @override
  String get circleDetailsButtonTooltip => 'تفاصيل الدائرة';

  @override
  String get circleDetailsTitle => 'تفاصيل الدائرة';

  @override
  String circleDetailsMembersWithEpoch(String members, int epoch) {
    final intl.NumberFormat epochNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String epochString = epochNumberFormat.format(epoch);

    return '$members · الحقبة $epochString';
  }

  @override
  String circleDetailsMetaWithExpiry(String meta, String expiry) {
    return '$meta · انتهاء $expiry';
  }

  @override
  String circleDetailsExpiryMinutesShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString دقيقة',
      many: '$countString دقيقة',
      few: '$countString دقائق',
      two: 'دقيقتين',
      one: 'دقيقة واحدة',
      zero: '$countString دقيقة',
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
      other: '$countString ثانية',
      many: '$countString ثانية',
      few: '$countString ثوانٍ',
      two: 'ثانيتين',
      one: 'ثانية واحدة',
      zero: '$countString ثانية',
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
      other: 'نحو $countString دقيقة',
      many: 'نحو $countString دقيقة',
      few: 'نحو $countString دقائق',
      two: 'نحو دقيقتين',
      one: 'نحو دقيقة واحدة',
      zero: 'نحو $countString دقيقة',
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
      other: '$countString ثانية',
      many: '$countString ثانية',
      few: '$countString ثوانٍ',
      two: 'ثانيتين',
      one: 'ثانية واحدة',
      zero: '$countString ثانية',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySemantics(String meta, String expiry) {
    return '$meta. يطلب Haven من المُرحِّلات أن تُسقِط بعد $expiry تحديثات الموقع التي ترسلها أنت إلى هذه الدائرة.';
  }

  @override
  String get circleDetailsRelaysHeading => 'مُرحِّلات هذه الدائرة';

  @override
  String get circleDetailsNoRelays => '(لا شيء مسجّل)';

  @override
  String get circleDetailsRelaysNote =>
      'تمرّ التحديثات المشفّرة لهذه الدائرة عبر هذه المُرحِّلات. وقد حُدِّدت عند إنشاء الدائرة، ولا يمكن تغييرها في Haven بعد، ولا تؤثّر فيها التعديلات على قائمة مُرحِّلاتك.';

  @override
  String get circleDetailsAddMember => 'إضافة عضو';

  @override
  String get circleDetailsLeaveCircle => 'مغادرة الدائرة';

  @override
  String get circleDetailsLeavingInProgress => 'جارٍ مغادرة الدائرة…';

  @override
  String get leaveCircleDialogTitle => 'مغادرة الدائرة';

  @override
  String get leaveCircleDialogBody =>
      'هل تريد مغادرة هذه الدائرة؟ ستتوقّف عن إرسال موقعك إلى أعضائها وعن رؤية مواقعهم. ويبقى آخر موقع أرسلته على هواتفهم مدة تصل إلى يوم. ولا يمكنك التراجع عن هذا: ستحتاج إلى دعوة جديدة للانضمام من جديد.';

  @override
  String get leaveDisbandedCircleDialogBody =>
      'انتهت هذه الدائرة، فلم يعد يُشارَك معها أي شيء. ومغادرة الدائرة تزيلها من هذا الهاتف.';

  @override
  String get leaveRemovedCircleDialogBody =>
      'انتهت عضويتك في هذه الدائرة، فلم يعد يُشارَك معها أي شيء. ومغادرة الدائرة تزيلها من هذا الهاتف.';

  @override
  String get leaveCircleDialogAdminNote =>
      'أنت من مشرفي هذه الدائرة. وقبل مغادرتك، يحاول Haven تعيين عضو آخر مشرفًا كي تواصل الدائرة عملها.';

  @override
  String get leaveCircleConfirm => 'مغادرة';

  @override
  String get leaveCircleIdentityUnavailable => 'الهوية غير متاحة';

  @override
  String get leaveCircleSuccess => 'تمت مغادرة الدائرة بنجاح';

  @override
  String get leaveCircleError => 'تعذّرت مغادرة الدائرة';

  @override
  String get legacyCircleRecreateCta => 'إعادة إنشاء الدائرة';

  @override
  String get storageResetTitle => 'تم تحديث Haven';

  @override
  String get storageResetKept =>
      'هويتك لم تتغيّر، ويبقى الملف الشخصي العام الذي نشرته من قبل كما هو.';

  @override
  String get storageResetLost =>
      'للانتقال إلى محرّك التشفير الجديد في Haven، أُزيلت الدوائر التي أُنشئت قبل هذا التحديث. أعد إنشاءها وادعُ أعضاءها من جديد. وأُزيلت أيضًا الأسماء المستعارة التي أعطيتها للأشخاص قبل هذا التحديث، وأي تغيير في الملف الشخصي لم يكتمل حفظه حتى ذلك الحين.';

  @override
  String get storageResetRelays =>
      'أعاد هذا التحديث إعدادات المُرحِّلات إلى الإعدادات الافتراضية في Haven. لن تُنشر هذه الإعدادات حتى تتابع أو تعود من إعدادات المُرحِّلات، لذا يمكنك إضافة مُرحِّلاتك الخاصة أولًا.';

  @override
  String get storageResetContinue => 'متابعة';

  @override
  String get storageResetOpenRelaySettings => 'إعدادات المُرحِّلات';

  @override
  String get storageResetAcknowledgeFailed =>
      'تعذّر على Haven حفظ إجابتك. وإلى أن تُحفظ، لن ينشر Haven إعدادات المُرحِّلات الخاصة بك ولا مفتاح الدعوة، فلا يمكن لأحد دعوتك بعد. أعد المحاولة، وإلا فسيسألك Haven من جديد عند فتحه في المرة القادمة.';

  @override
  String get circlesPanelCollapsedAnnouncement => 'لوحة الدوائر مطوية';

  @override
  String get circlesPanelExpandedAnnouncement => 'لوحة الدوائر مفتوحة';

  @override
  String get circlesPanelSlightlyOpenAnnouncement =>
      'لوحة الدوائر مفتوحة قليلًا';

  @override
  String get circlesPanelHalfOpenAnnouncement => 'لوحة الدوائر مفتوحة نصفيًا';

  @override
  String get circleMemberAnnouncementSelf => 'أنت';

  @override
  String get circleMemberAnnouncementFallback => 'عضو';

  @override
  String get invitationsRefreshTooltip => 'تحديث الدعوات';

  @override
  String get invitationsLoadError => 'تعذّر تحميل الدعوات';

  @override
  String invitationsNoticeRefused(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'لم يسمح $countString من مُرحِّلات صندوق الوارد لتطبيق Haven بقراءة دعواتك، لذا لن تصلك أي دعوة أُرسِلت إليها فقط. في إعدادات المُرحِّلات، أزِلها أو أضف مُرحِّلًا آخر.',
      many:
          'لم يسمح $countString من مُرحِّلات صندوق الوارد لتطبيق Haven بقراءة دعواتك، لذا لن تصلك أي دعوة أُرسِلت إليها فقط. في إعدادات المُرحِّلات، أزِلها أو أضف مُرحِّلًا آخر.',
      few:
          'لم يسمح $countString من مُرحِّلات صندوق الوارد لتطبيق Haven بقراءة دعواتك، لذا لن تصلك أي دعوة أُرسِلت إليها فقط. في إعدادات المُرحِّلات، أزِلها أو أضف مُرحِّلًا آخر.',
      two:
          'لم يسمح اثنان من مُرحِّلات صندوق الوارد لتطبيق Haven بقراءة دعواتك، لذا لن تصلك أي دعوة أُرسِلت إليهما فقط. في إعدادات المُرحِّلات، أزِلهما أو أضف مُرحِّلًا آخر.',
      one:
          'أحد مُرحِّلات صندوق الوارد لم يسمح لتطبيق Haven بقراءة دعواتك، لذا لن تصلك أي دعوة أُرسِلت إليه فقط. في إعدادات المُرحِّلات، أزِله أو أضف مُرحِّلًا آخر.',
      zero:
          'لم يسمح $countString من مُرحِّلات صندوق الوارد لتطبيق Haven بقراءة دعواتك، لذا لن تصلك أي دعوة أُرسِلت إليها فقط. في إعدادات المُرحِّلات، أزِلها أو أضف مُرحِّلًا آخر.',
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
      other: 'وصلت $countString دعوة لكن تعذّر حفظها على هذا الجهاز.',
      many: 'وصلت $countString دعوةً لكن تعذّر حفظها على هذا الجهاز.',
      few: 'وصلت $countString دعوات لكن تعذّر حفظها على هذا الجهاز.',
      two: 'وصلت دعوتان لكن تعذّر حفظهما على هذا الجهاز.',
      one: 'وصلت دعوة لكن تعذّر حفظها على هذا الجهاز.',
      zero: 'وصلت دعوات لكن تعذّر حفظها على هذا الجهاز.',
    );
    return '$_temp0';
  }

  @override
  String get invitationsNoticeOffline =>
      'تعذّر على Haven الوصول إلى مُرحِّلات صندوق الوارد الخاصة بك، لذا لا يمكن أن تظهر الدعوات الجديدة حاليًا.';

  @override
  String get invitationsNoticeIncomplete =>
      'تعذّر على Haven إكمال فحص جميع مُرحِّلات صندوق الوارد الخاصة بك، لذا قد لا تظهر بعض الدعوات حاليًا.';

  @override
  String get invitationsNoticeOpenRelaySettings => 'إعدادات المُرحِّلات';

  @override
  String get invitationsEmptyTitle => 'لا توجد دعوات';

  @override
  String get invitationsEmptyMessage =>
      'عندما يدعوك أحدهم إلى دائرة، ستظهر هنا.';

  @override
  String get refreshRingSemanticNoInbox =>
      'لا يوجد صندوق وارد مُهيَّأ، يفتح إعدادات المُرحِّلات';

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
      other: 'تم فحص $checkedString من أصل $totalString مُرحِّل',
      many: 'تم فحص $checkedString من أصل $totalString مُرحِّلًا',
      few: 'تم فحص $checkedString من أصل $totalString مُرحِّلات',
      two: 'تم فحص $checkedString من أصل مُرحِّلَين',
      one: 'تم فحص $checkedString من أصل مُرحِّل واحد',
      zero: 'تم فحص $checkedString من أصل $totalString مُرحِّل',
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
      other: 'تم فحص الدعوات على جميع المُرحِّلات، وعددها $totalString',
      many: 'تم فحص الدعوات على جميع المُرحِّلات، وعددها $totalString',
      few: 'تم فحص الدعوات على جميع المُرحِّلات، وعددها $totalString',
      two: 'تم فحص الدعوات على المُرحِّلَين كليهما',
      one: 'تم فحص الدعوات على المُرحِّل',
      zero: 'تم فحص الدعوات على جميع المُرحِّلات',
    );
    return '$_temp0';
  }

  @override
  String get refreshRingSemanticInboxNone => 'تعذّر فحص الدعوات على أي مُرحِّل';

  @override
  String refreshRingSemanticInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'تم فحص الدعوات على $okString من المُرحِّلات من أصل $totalString';
  }

  @override
  String get refreshRingAnnouncementChecking => 'جارٍ فحص المُرحِّلات';

  @override
  String get refreshRingAnnouncementInboxAll =>
      'تم فحص الدعوات على كل المُرحِّلات';

  @override
  String refreshRingAnnouncementInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'تم فحص الدعوات على $okString من المُرحِّلات من أصل $totalString';
  }

  @override
  String get refreshRingAnnouncementInboxNone =>
      'تعذّر فحص الدعوات على أي مُرحِّل';

  @override
  String get refreshRingAnnouncementNoInbox => 'لا يوجد صندوق وارد مُهيَّأ';

  @override
  String get identityTitle => 'الهوية';

  @override
  String get identityLoadError =>
      'حدث خطأ ما أثناء تحميل هويتك. يُرجى إعادة المحاولة.';

  @override
  String get identityMissingTitle => 'لا توجد هوية';

  @override
  String get identityMissingMessage =>
      'ضاعت هويتك. أعدّ هوية جديدة لمواصلة استخدام Haven.';

  @override
  String get identitySetUpCta => 'إعداد الهوية';

  @override
  String get identityUnreadableTitle => 'الهوية غير متاحة بعد';

  @override
  String get identityUnreadableMessage =>
      'لا يستطيع Haven قراءة هويتك على هذا الهاتف الآن. ولا يعني ذلك أنها ضاعت: يواصل Haven المحاولة، ويعرضها هنا بمجرّد أن تصبح قراءتها ممكنة.';

  @override
  String get identityPublicKeyQrTitle => 'رمز QR للمفتاح العام';

  @override
  String get identityPublicKeyQrSubtitle => 'كيف يدعوك الآخرون إلى الدوائر';

  @override
  String get identityAdvancedTitle => 'متقدّم';

  @override
  String get identityAdvancedSubtitle => 'المفتاح العام، المفتاح السري، الحذف';

  @override
  String get profileIsPublicNoticeTitle => 'ملفك الشخصي عام';

  @override
  String get profileIsPublicNoticeBody =>
      'اسمك المعروض وصورتك مرئيان لأي شخص على شبكة Nostr، لا لأعضاء دوائرك فقط. شارِك فقط ما ترتاح لجعله عامًا.';

  @override
  String get identityAdvancedExportError =>
      'تعذّر تصدير المفتاح السري. يُرجى إعادة المحاولة.';

  @override
  String get identityAdvancedDeleteTitle => 'حذف الهوية؟';

  @override
  String get identityAdvancedDeleteBody =>
      'يحذف هذا هويتك وكل بيانات دوائرك من هذا الهاتف. أما ما نُشِر تحتها بالفعل فيبقى مكانه: اسمك ومفاتيحك على المُرحِّلات التي لديها نسخة منها، وصورتك على أي مستضيف صور رُفِعت إليه. وتأكّد من أنك نسخت مفتاحك السري احتياطيًا إن أردت استعادة هويتك.';

  @override
  String get identityAdvancedDeleteConfirm => 'حذف';

  @override
  String get identityAdvancedDeletedSnack => 'تم حذف الهوية';

  @override
  String get identityAdvancedDeleteError =>
      'تعذّر حذف الهوية. يُرجى إعادة المحاولة.';

  @override
  String get identityAdvancedDeletingProgress => 'جارٍ حذف هويتك…';

  @override
  String identityAdvancedCopiedToClipboard(String label) {
    return 'تم نسخ $label إلى الحافظة';
  }

  @override
  String get identityAdvancedSecretCopiedWarning =>
      'تم نسخ المفتاح السري. تحذير: قد تقرأ تطبيقات أخرى حافظتك. الصقه في مكان آمن وامسح حافظتك.';

  @override
  String get identityAdvancedMissingBody => 'لم تُعدّ أي هوية.';

  @override
  String get identityAdvancedPublicKeyLabel => 'المفتاح العام';

  @override
  String get identityAdvancedPublicKeyHexLabel => 'المفتاح العام (hex)';

  @override
  String get identityAdvancedCopyValue => 'المفتاح العام';

  @override
  String get identityAdvancedCopyPublicKeyTooltip => 'نسخ المفتاح العام';

  @override
  String get identityAdvancedCopyHexTooltip => 'نسخ hex';

  @override
  String get identityAdvancedSecretKeyTitle => 'المفتاح السري';

  @override
  String get identityAdvancedSecretKeyWarning =>
      'يمنح مفتاحك السري وصولًا كاملًا إلى هويتك. لا تشاركه مع أي أحد أبدًا.';

  @override
  String get identityAdvancedRevealSecretKey => 'إظهار المفتاح السري';

  @override
  String get identityAdvancedHideSecretKey => 'إخفاء المفتاح السري';

  @override
  String get identityAdvancedCopySecretKeyTooltip => 'نسخ المفتاح السري';

  @override
  String get identityAdvancedDeleteIdentityCta => 'حذف الهوية';

  @override
  String get qrCodeLoadError =>
      'حدث خطأ ما أثناء تحميل مفتاحك العام. يُرجى إعادة المحاولة.';

  @override
  String get qrCodeYourPublicKeyLabel => 'مفتاحك العام';

  @override
  String get qrCodeWhatIsThisTitle => 'ما هذا؟';

  @override
  String get qrCodeExplainerKeys =>
      'يعمل Haven على Nostr، وهي شبكة مفتوحة لا يقف خلفها حساب شركة ولا تسجيل. هويتك مجرّد زوج من المفاتيح: مفتاح سري تحتفظ به أنت وحدك، وهذا المفتاح العام المُشتقّ منه.';

  @override
  String get qrCodeExplainerUsername =>
      'يعمل مفتاحك العام كاسم مستخدم آمن للمشاركة. يمسح الناس هذا الرمز، أو يلصقون مفتاحك العام، لدعوتك إلى دائرة. ومشاركته لا يمكن أن تكشف مكانك. أما اسمك المعروض وصورتك فهما علنيّان بالفعل، لذا لا يضيف هذا شيئًا.';

  @override
  String get displayNameCardTitle => 'الاسم المعروض';

  @override
  String get displayNameCardLoadError =>
      'تعذّر تحميل اسمك المعروض. حاول لاحقًا.';

  @override
  String get displayNameCardHint => 'أدخل اسمك المعروض';

  @override
  String get displayNameCardSavedLabel => 'تم حفظ الاسم المعروض';

  @override
  String get displayNameCardSaveLabel => 'حفظ الاسم المعروض';

  @override
  String get displayNameCardSavingLabel => 'جارٍ حفظ الاسم المعروض';

  @override
  String get displayNameCardRetryLabel => 'فشل الحفظ. أعد المحاولة';

  @override
  String get displayNameCardSavedAnnouncement => 'تم حفظ الاسم المعروض';

  @override
  String get displayNameCardSaveFailedAnnouncement => 'فشل الحفظ، أعد المحاولة';

  @override
  String get npubQrCopiedSnack => 'تم نسخ المفتاح العام إلى الحافظة';

  @override
  String get npubQrCopyButton => 'نسخ المفتاح العام';

  @override
  String get circleMemberPublicKeyCopied => 'تم نسخ المفتاح العام إلى الحافظة';

  @override
  String get circleMemberCopyPublicKeyHint => 'نسخ المفتاح العام';

  @override
  String get circleMemberSetNicknameMenuItem => 'تعيين اسم مستعار';

  @override
  String get circleMemberCopyPublicKeyMenuItem => 'نسخ المفتاح العام';

  @override
  String get memberProfileRefreshErrorGeneric =>
      'تعذّر تحديث الملفات الشخصية. يُرجى إعادة المحاولة.';

  @override
  String get memberDetailSheetTitle => 'تفاصيل العضو';

  @override
  String get memberNicknameSheetHint => 'أدخل اسمًا مستعارًا';

  @override
  String get memberNicknameSheetLabel => 'اسم مستعار';

  @override
  String get memberNicknameSheetSave => 'حفظ الاسم المستعار';

  @override
  String get memberNicknameSheetClear => 'مسح الاسم المستعار';

  @override
  String get memberNicknameSheetSavedAnnouncement => 'تم حفظ الاسم المستعار';

  @override
  String get memberNicknameSheetClearedAnnouncement => 'تم مسح الاسم المستعار';

  @override
  String get memberNicknameSheetSavedLabel => 'تم حفظ الاسم المستعار';

  @override
  String get memberNicknameSheetNoneLabel => 'لا يوجد اسم مستعار';

  @override
  String get memberNicknameSheetSavingLabel => 'جارٍ حفظ الاسم المستعار';

  @override
  String get memberNicknameSheetRetryLabel =>
      'لم يُحفظ الاسم المستعار. أعد المحاولة';

  @override
  String get memberNicknameSheetSaveFailedAnnouncement =>
      'لم يُحفظ الاسم المستعار، أعد المحاولة';

  @override
  String get npubQrScanLabel => 'امسح لإضافتي';

  @override
  String get npubQrSemanticsLabel => 'رمز QR لمفتاحك العام';

  @override
  String get photoHeaderRemoveTitle => 'إزالة صورة الملف الشخصي؟';

  @override
  String get photoHeaderRemoveBody =>
      'يؤدي هذا إلى إزالة صورتك من ملفك الشخصي العام. ويبقى ملف الصورة على أي خادم رُفِع إليه، وتبقى النسخ التي نزّلها آخرون بالفعل عندهم.';

  @override
  String get photoHeaderEditPhoto => 'تعديل الصورة';

  @override
  String get photoHeaderRemove => 'إزالة';

  @override
  String get photoHeaderViewPhotoSemantics => 'عرض صورة الملف الشخصي';

  @override
  String get photoHeaderAddPhotoSemantics => 'إضافة صورة ملف شخصي';

  @override
  String get photoHeaderChangePhotoSemantics => 'تغيير صورة الملف الشخصي';

  @override
  String get avatarPickerPhotoUpdatedAnnouncement => 'تم تحديث الصورة.';

  @override
  String get avatarPickerPhotoRemoved => 'تمت إزالة الصورة.';

  @override
  String get avatarPickerRemoveError =>
      'تعذّرت إزالة صورتك. يُرجى إعادة المحاولة.';

  @override
  String get avatarPickerUpdateError =>
      'تعذّر تحديث صورتك. يُرجى إعادة المحاولة.';

  @override
  String get avatarPickerCropTitle => 'اقتصاص الصورة';

  @override
  String get avatarPickerCropDone => 'تم';

  @override
  String get avatarPickerCropCancel => 'إلغاء';

  @override
  String get avatarFullscreenClose => 'إغلاق';

  @override
  String get avatarFullscreenSemantics => 'صورة الملف الشخصي، ملء الشاشة';

  @override
  String get avatarFullscreenLoadError => 'تعذّر تحميل الصورة';

  @override
  String get mapLocationOffMessage =>
      'فعّل الموقع لترى نفسك ودوائرك على الخريطة.';

  @override
  String get mapGettingLocation => 'جارٍ تحديد الموقع...';

  @override
  String get mapLocationOffTitle => 'الموقع مُعطّل';

  @override
  String get mapLocationErrorTitle => 'خطأ في الموقع';

  @override
  String get mapLocationUnavailable => 'الموقع غير متاح مؤقتًا';

  @override
  String get mapLocationNoPermissionTitle => 'لا يستطيع Haven استخدام موقعك';

  @override
  String get mapLocationSharingStoppedServiceOff =>
      'الموقع مُعطّل على هذا الجهاز، لذا توقّف Haven عن مشاركة موقعك مع دوائرك. فعّل الموقع لتُستأنف المشاركة.';

  @override
  String get mapLocationSharingStoppedPermission =>
      'لم يعد لدى Haven إذن باستخدام موقعك، فتوقّفت مشاركته. اسمح بالوصول إلى الموقع لتُستأنف المشاركة.';

  @override
  String get mapLocationSharingStoppedPermissionSettings =>
      'وصول تطبيق Haven إلى موقعك مُعطّل في إعدادات النظام، لذا توقّفت المشاركة. اسمح به من هناك لتُستأنف المشاركة.';

  @override
  String get mapLocationSharingStoppedBoth =>
      'توقّف Haven عن مشاركة موقعك. فعّل الموقع على هذا الجهاز، واسمح لتطبيق Haven باستخدامه.';

  @override
  String get mapLocationSharingStoppedUnknown =>
      'لم يعد Haven يتلقّى موقعك، لذا توقّفت المشاركة. تحقّق من أنّ الموقع مُفعّل وأنّ تطبيق Haven مسموح له باستخدامه.';

  @override
  String get mapLocationAccessRestoredAnnouncement =>
      'عاد الوصول إلى الموقع. يشارك Haven موقعك من جديد.';

  @override
  String get clockSkewTitle => 'ساعة هذا الهاتف غير مضبوطة';

  @override
  String get clockSkewBodyRejected =>
      'هناك مُرحِّلات ترفض الوقت الذي يسجّله هذا الهاتف على ما يرسله Haven، لذا قد لا يصل موقعك إلى دوائرك، وقد لا يتمكّن الآخرون من دعوتك. ولحلّ المشكلة، يُرجى تفعيل ضبط التاريخ والوقت تلقائيًا في إعدادات النظام.';

  @override
  String get clockSkewBodyBehind =>
      'هذا الهاتف متأخّر في التوقيت عن بقية أعضاء دوائرك، فهو يرسل تحديثات موقعك، لكن تنتهي صلاحيتها مبكرًا، فقد لا يرى أعضاء دوائرك بعضها أو كلها. فعّل ضبط التاريخ والوقت تلقائيًا في إعدادات النظام لحلّ المشكلة.';

  @override
  String get clockSkewResolvedAnnouncement => 'انتهت مشكلة الساعة.';

  @override
  String get clockSkewTitleDisagreement => 'ساعة في إحدى دوائرك غير مضبوطة';

  @override
  String get clockSkewBodyDisagreement =>
      'تختلف ساعة هذا الهاتف عن ساعة عضو آخر بدقيقتين أو أكثر. وإن كان الخلل في ساعة هذا الهاتف، فقد تنتهي صلاحية تحديثات موقعك قبل أن يراها أحد. فعّل ضبط التاريخ والوقت تلقائيًا في إعدادات النظام لتستبعد أن يكون الخلل في هذا الهاتف.';

  @override
  String get clockSkewDisagreementResolvedAnnouncement => 'انتهى تحذير الساعة.';

  @override
  String get sharingHealthTitleStopped => 'توقّفت مشاركة الموقع';

  @override
  String get sharingHealthTitleNotSending => 'لا تتم مشاركة موقعك';

  @override
  String get sharingHealthTitleNotReceiving => 'لا تصلك مواقع الأعضاء';

  @override
  String sharingHealthNoUpdatesMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'لا تحديثات منذ نحو $countString دقيقة',
      many: 'لا تحديثات منذ نحو $countString دقيقة',
      few: 'لا تحديثات منذ نحو $countString دقائق',
      two: 'لا تحديثات منذ نحو دقيقتين',
      one: 'لا تحديثات منذ نحو دقيقة واحدة',
      zero: 'لا تحديثات منذ أقل من دقيقة',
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
      other: 'لا تحديثات منذ نحو $countString ساعة',
      many: 'لا تحديثات منذ نحو $countString ساعة',
      few: 'لا تحديثات منذ نحو $countString ساعات',
      two: 'لا تحديثات منذ نحو ساعتين',
      one: 'لا تحديثات منذ نحو ساعة واحدة',
      zero: 'لا تحديثات منذ أقل من ساعة',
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
      other: 'لا تحديثات منذ نحو $countString يوم',
      many: 'لا تحديثات منذ نحو $countString يومًا',
      few: 'لا تحديثات منذ نحو $countString أيام',
      two: 'لا تحديثات منذ نحو يومين',
      one: 'لا تحديثات منذ نحو يوم واحد',
      zero: 'لا تحديثات منذ أقل من يوم',
    );
    return '$_temp0';
  }

  @override
  String get sharingHealthRepairAction => 'إصلاح';

  @override
  String get sharingHealthRepairScheduled =>
      'سيُصلح Haven هذه الدائرة بعد أن ينتهي هذا الهاتف من استقبال أي تغييرات أخرى فيها. وسيلحق الآخرون بذلك بعد أن تستقبل هواتفهم الإصلاح.';

  @override
  String get sharingHealthRepairNothingToDo =>
      'لا شيء يحتاج إلى إصلاح الآن. وسيواصل Haven المحاولة.';

  @override
  String get sharingHealthRepairUnresolvedAnnouncement =>
      'ما زالت مشاركة الموقع لا تعمل.';

  @override
  String get sharingHealthResumedAnnouncement => 'تعمل مشاركة الموقع من جديد.';

  @override
  String get sharingHealthTitleQuarantined =>
      'لا يستطيع Haven فتح هذه الدائرة الآن';

  @override
  String get sharingHealthBodyQuarantined =>
      'حدث خطأ أثناء تحميل هذه الدائرة على هذا الهاتف. الدائرة لا تزال موجودة.';

  @override
  String get sharingHealthTitleDisbanded => 'انتهت هذه الدائرة';

  @override
  String get sharingHealthBodyDisbanded =>
      'أنهى مشرفٌ هذه الدائرة، فلم يعد يُشارَك معها أي شيء. ولإزالتها من هذا الهاتف، يمكن مغادرتها.';

  @override
  String get sharingHealthTitleRemoved => 'انتهت عضويتك في هذه الدائرة';

  @override
  String get sharingHealthBodyRemoved =>
      'لم يعد يُشارَك أي شيء مع هذه الدائرة. وإن دُعيت إليها من جديد، فقبول الدعوة يعيدها. ولإزالتها من هذا الهاتف، يمكن مغادرتها.';

  @override
  String get sharingHealthQuarantineRetryHint =>
      'يحاول تحميل هذه الدائرة مرة أخرى';

  @override
  String get sharingHealthQuarantineRetryFailedAnnouncement =>
      'ما زال Haven لا يستطيع فتح هذه الدائرة.';

  @override
  String get sharingHealthTitleUnrecoverable =>
      'توقّفت هذه الدائرة عن العمل على هذا الهاتف';

  @override
  String get sharingHealthBodyUnrecoverable =>
      'لم يعد Haven قادرًا على إرسال التحديثات في هذه الدائرة أو استقبالها على هذا الهاتف. يُرجى الطلب من أحد مشرفيها أن يزيلك ثم يضيفك من جديد. وإن لم يستطع أحد ذلك، فيمكن إنشاء دائرة جديدة مع الأشخاص أنفسهم.';

  @override
  String get sharingHealthTitleStalled =>
      'لا يستطيع Haven قراءة تحديثات هذه الدائرة';

  @override
  String get sharingHealthBodyStalled =>
      'يبدو أنّ هذا الهاتف فاته تغييرٌ في الدائرة، ولم يعثر عليه على المُرحِّلات. يُرجى الطلب من أحد مشرفيها أن يزيلك ثم يضيفك من جديد. وإن لم يستطع أحد ذلك، فيمكن إنشاء دائرة جديدة مع الأشخاص أنفسهم.';

  @override
  String get sharingHealthTitlePaused => 'أوقف Haven هذه الدائرة مؤقتًا';

  @override
  String get sharingHealthBodyCollision =>
      'وجد Haven مشكلة في هذه الدائرة على هذا الهاتف، فأوقف المشاركة معها حفاظًا على خصوصية موقعك. ومغادرة الدائرة هي السبيل الوحيد لحلّ ذلك. ويتطلّب الانضمام إليها من جديد دعوةً جديدة.';

  @override
  String get sharingHealthBodyCannotCheck =>
      'تعذّر على Haven التحقق من هذه الدائرة على هذا الهاتف، فأوقف المشاركة معها مؤقتًا حفاظًا على خصوصية موقعك. وسيعيد Haven التحقق منها تلقائيًا.';

  @override
  String get sharingHealthTitleLeaving => 'جارٍ مغادرة هذه الدائرة';

  @override
  String get sharingHealthBodyLeaving =>
      'لا يُشارَك أي شيء مع هذه الدائرة ريثما يُنهي Haven مغادرتها. وقد يستغرق ذلك نحو يوم. وتختفي الدائرة من هذا الهاتف عند الانتهاء.';

  @override
  String get sharingHealthBodyRemovalUnmade =>
      'لم تُنفَّذ عملية إزالة طلبتها، لذا أوقف Haven مؤقتًا مشاركة موقعك مع هذه الدائرة كي لا يصل إلى أيّ شخص حاولت إزالته.';

  @override
  String get sharingHealthBodyRemovalUnmadeNoNotice =>
      'لم تُنفَّذ عملية إزالة طلبتها، لذا أوقف Haven مؤقتًا مشاركة موقعك مع هذه الدائرة كي لا يصل إلى أيّ شخص حاولت إزالته. يُرجى فتح قائمة الأعضاء لمعرفة مَن لا يزال في الدائرة.';

  @override
  String get sharingHealthBodyDepartureDue =>
      'غادر شخصٌ هذه الدائرة ولم تكتمل مغادرته بعد. وإلى أن تكتمل، لا يشارك Haven موقعك مع هذه الدائرة.';

  @override
  String get sharingHealthTitleBackgroundPaused =>
      'المشاركة في الخلفية متوقّفة مؤقتًا لهذه الدائرة';

  @override
  String get sharingHealthBodyAwaitsForeground =>
      'تغيّرت مُرحِّلات هذه الدائرة بينما كان Haven في الخلفية. ويُكمل Haven الانتقال إلى المُرحِّلات الجديدة ما دام مفتوحًا، أو في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه. وإلى أن يكتمل ذلك، لا تتم المشاركة مع هذه الدائرة في الخلفية.';

  @override
  String get sharingHealthBodyAwaitingRelays =>
      'تغييرٌ في هذه الدائرة بانتظار أن يؤكّده أحد المُرحِّلات. وحتى ذلك الحين، لا يرسل Haven موقعك إلى هذه الدائرة ولا يعرض مواقع جديدة منها. ويواصل Haven المحاولة ما دام مفتوحًا، وكذلك في الخلفية إذا كان مسموحًا لتطبيق Haven باستئناف المشاركة من تلقاء نفسه.';

  @override
  String get sharingHealthTitleRelaysRequireAuth =>
      'لا تقبل مُرحِّلات هذه الدائرة رسائل Haven';

  @override
  String get sharingHealthBodyRelaysRequireAuth =>
      'لا تقبل مُرحِّلات هذه الدائرة الرسائل إلا من تطبيق يُثبت لها هوية حسابه. ولا يفعل Haven ذلك عند إرسال رسائل الدائرة، لأنّ ذلك يكشف للمُرحِّلات مَن يرسلها. لذا لا يمكن أن يصل موقعك ولا تغييراتك إلى هذه الدائرة. ولمواصلة المشاركة مع هؤلاء الأشخاص، يُرجى إنشاء دائرة جديدة.';

  @override
  String get sharingHealthBodyAcknowledged =>
      'قبِل أحد المُرحِّلات تغييرًا في هذه الدائرة، ويعمل Haven على إكماله. وحتى ذلك الحين، تبقى تحديثات هذه الدائرة معلّقة.';

  @override
  String get sharingHealthBodyStagedWithoutRecord =>
      'تعذّر حفظ تغييرٍ في هذه الدائرة، فلم يُرسَل. وسيعالج Haven الأمر في موعدٍ أقصاه تشغيله في المرة القادمة، وحتى ذلك الحين تبقى تحديثات هذه الدائرة معلّقة.';

  @override
  String get sharingHealthBodyStoredInput =>
      'لدى هذا الهاتف تحديثات لهذه الدائرة لم يتمكّن من معالجتها بعد. وإلى أن يعالجها، لا يشارك Haven موقعك مع هذه الدائرة.';

  @override
  String get sharingHealthBodySessionHeld =>
      'لا يزال Haven يُغلق اتصاله الأخير، لذا توقّفت مشاركة الموقع مؤقتًا. وتُستأنف المشاركة بمجرّد انتهاء ذلك. وإعادة تشغيل هاتفك تحلّ ذلك دائمًا.';

  @override
  String get sharingHealthRepairHintAnyMember =>
      'يعيد الاتصال بالمُرحِّلات، ويعيد محاولة إرسال موقعك، وقد يمنح هذه الدائرة مفاتيح تشفير جديدة';

  @override
  String get sharingHealthAttentionAnnouncement =>
      'تتطلّب مشاركة الموقع في هذه الدائرة انتباهك. ويمكن معرفة السبب بفتح تفاصيل الدائرة.';

  @override
  String changeNoticeArrivedAnnouncement(String circleName) {
    return 'هناك ما يتطلّب انتباهك بشأن التغييرات الأخيرة في الدائرة $circleName. ويمكن قراءته بفتح تفاصيل تلك الدائرة.';
  }

  @override
  String get circleDetailsAttentionTooltip =>
      'تفاصيل الدائرة، بحاجة إلى انتباه';

  @override
  String circleRowAttentionSemantics(String circleName) {
    return '$circleName، بحاجة إلى انتباه';
  }

  @override
  String get changeNoticeHeading => 'التغييرات في هذه الدائرة';

  @override
  String get changeNoteRemovalUndone =>
      'لم يُنفَّذ تغييرٌ في هذه الدائرة. وإن كان هذا التغيير يُزيل أحدًا، فمن كان سيُزال لا يزال في الدائرة، ويستطيع رؤية ما يُشارَك معها.';

  @override
  String get changeNoteChangeUndone =>
      'لم يُنفَّذ تغييرٌ في هذه الدائرة، فلم يتغيّر شيء. وإن كان التغيير منك وكنت ما زلت بحاجة إليه، فيمكن إجراؤه من جديد.';

  @override
  String get changeNoteMayBeOutOfStep =>
      'ربما وصل تغييرٌ في هذه الدائرة إلى الآخرين دون علم هذا الهاتف، فقد يكون هذا الهاتف غير متزامن معهم.';

  @override
  String get changeNoteReinviteOwed =>
      'أحد من دعوتهم مُدرَج في هذه الدائرة لكنه لا يستطيع الانضمام، لأنّ Haven لا يستطيع إرسال الدعوة إليه. يُرجى إزالته ثم إضافته من جديد.';

  @override
  String get changeNoteChangeUnrecorded =>
      'تعذّر حفظ تغييرٍ في هذه الدائرة، فلم يُرسَل.';

  @override
  String get changeNoteQueuedChangeDropped =>
      'أُلغي تغييرٌ كان ينتظر التنفيذ في هذه الدائرة، لأنه لم يعد ممكنًا تنفيذه كما طُلب. وربما نُفِّذ بالفعل بطريقة أخرى.';

  @override
  String get changeNoteQueuedChangesHeld =>
      'لا تزال بعض التغييرات في هذه الدائرة تنتظر التنفيذ.';

  @override
  String get changeNoteQueuedRemovalDropped =>
      'لم تُنفَّذ عملية إزالة طلبتها في هذه الدائرة. وربما لا يزال في الدائرة أيّ شخص حاولت إزالته.';

  @override
  String get changeNoteChangeWithdrawn =>
      'حلّ تغييرٌ أجراه عضو آخر في هذه الدائرة محلّ أحد تغييراتك، فلم يُنفَّذ تغييرك. ويمكن إجراؤه من جديد إن كنت ما زلت بحاجة إليه.';

  @override
  String get changeNoteWelcomeOwed =>
      'تعذّر على Haven التأكّد من إرسال دعوةٍ للانضمام إلى هذه الدائرة. وإن لم ينضمّ الشخص المدعوّ، فيُرجى إزالته ثم إضافته من جديد لإرسال دعوة جديدة. وإن لم يُفِد ذلك، فقد يحتاج هذا الشخص إلى تغيير المُرحِّلات التي يستقبل الدعوات عليها.';

  @override
  String get changeNoteWelcomeTooLarge =>
      'تعذّر إرسال دعوةٍ للانضمام إلى هذه الدائرة، لأنّ حجم الدعوة أكبر مما يقبله أيّ مُرحِّل من المُرحِّلات التي يستقبل الشخص المدعوّ الدعوات عليها. ولن تفيد إعادة إضافته وحدها. فهو يحتاج أولًا إلى استقبال الدعوات على مُرحِّل يقبل رسائل أكبر حجمًا. وبعد ذلك، يمكنك إزالة هذا الشخص ثم إضافته من جديد.';

  @override
  String get changeNoteCircleFull =>
      'أُلغيت دعوةٌ كانت تنتظر إرسالها من هذه الدائرة، لأنّ الدائرة لا تتّسع لكل من كانت الدعوة ستضيفهم. ولم يُضَف أحد.';

  @override
  String get changeNoteUnreadLocation =>
      'تعذّر على هذا الهاتف فتح بعض التحديثات الأخيرة المُرسَلة إلى هذه الدائرة.';

  @override
  String get changeNoticeStillInCircleLabel => 'مَن لا يزال في الدائرة:';

  @override
  String get changeNoticeRemoveAgain => 'إعادة الإزالة';

  @override
  String get changeNoticeReviewMembers => 'مراجعة الأعضاء';

  @override
  String get changeNoticeKeepMembers => 'الإبقاء في الدائرة';

  @override
  String get changeNoticeKeepConfirmTitle => 'الإبقاء في الدائرة؟';

  @override
  String get changeNoticeKeepConfirmBody =>
      'لن يُوقف Haven المشاركة مع هذه الدائرة مؤقتًا بسبب هذه الإزالة بعد الآن. وأيّ شخص حاولت إزالته ولا يزال في الدائرة سيبقى فيها، ويستطيع رؤية موقعك كلما شاركه Haven مع هذه الدائرة.';

  @override
  String get changeNoticeKeepConfirmAction => 'الإبقاء';

  @override
  String circleMemberLastSeenMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'آخر ظهور قبل $countString دقيقة',
      many: 'آخر ظهور قبل $countString دقيقة',
      few: 'آخر ظهور قبل $countString دقائق',
      two: 'آخر ظهور قبل دقيقتين',
      one: 'آخر ظهور قبل دقيقة واحدة',
      zero: 'آخر ظهور قبل أقل من دقيقة',
    );
    return '$_temp0';
  }

  @override
  String get mapThisLocation => 'هذا الموقع';

  @override
  String get mapMemberFallbackName => 'عضو';

  @override
  String mapOpenInAppleMapsTitle(String label) {
    return 'فتح $label في Apple Maps؟';
  }

  @override
  String get mapOpenInAppleMapsBody =>
      'تُرسَل إحداثيات الخريطة فقط إلى Apple Maps، ولا يُرسَل أبدًا اسم أو هوية.';

  @override
  String get mapOpenInAppleMapsConfirm => 'فتح في Apple Maps';

  @override
  String get mapOpenMapsError => 'تعذّر فتح Maps';

  @override
  String get mapControlsZoomIn => 'تكبير';

  @override
  String get mapControlsZoomOut => 'تصغير';

  @override
  String get mapControlsRecenter => 'إعادة التوسيط';

  @override
  String get mapControlsRecenterFab => 'إعادة التوسيط على موقعي';

  @override
  String get mapAttributionCreditsButton => 'حقوق الخريطة والترخيص';

  @override
  String get userLocationMarkerSemantics => 'علامة موقعك';

  @override
  String userLocationMarkerApproximateSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'موقعك التقريبي، قبل $countString دقيقة',
      many: 'موقعك التقريبي، قبل $countString دقيقة',
      few: 'موقعك التقريبي، قبل $countString دقائق',
      two: 'موقعك التقريبي، قبل دقيقتين',
      one: 'موقعك التقريبي، قبل دقيقة واحدة',
      zero: 'موقعك التقريبي، قبل أقل من دقيقة',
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
      other: 'قبل $countString دقيقة',
      many: 'قبل $countString دقيقة',
      few: 'قبل $countString دقائق',
      two: 'قبل دقيقتين',
      one: 'قبل دقيقة واحدة',
      zero: 'قبل أقل من دقيقة',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerNamedSemantics(String name) {
    return 'علامة العضو $name';
  }

  @override
  String get memberMarkerGenericSemantics => 'علامة عضو';

  @override
  String memberMarkerLastSeenSemantics(String base, String age) {
    return '$base، آخر ظهور $age';
  }

  @override
  String memberMarkerOffScreenSemantics(String name, String direction) {
    return '$name خارج الشاشة نحو جهة $direction، اضغط للعرض';
  }

  @override
  String memberMarkerOffScreenGenericSemantics(String direction) {
    return 'أحد الأعضاء خارج الشاشة نحو جهة $direction، اضغط للعرض';
  }

  @override
  String get compassNorth => 'الشمال';

  @override
  String get compassNorthEast => 'الشمال الشرقي';

  @override
  String get compassEast => 'الشرق';

  @override
  String get compassSouthEast => 'الجنوب الشرقي';

  @override
  String get compassSouth => 'الجنوب';

  @override
  String get compassSouthWest => 'الجنوب الغربي';

  @override
  String get compassWest => 'الغرب';

  @override
  String get compassNorthWest => 'الشمال الغربي';

  @override
  String get commonAdd => 'إضافة';

  @override
  String get addRelaySheetTitleInbox => 'إضافة مُرحِّل صندوق وارد';

  @override
  String get addRelaySheetTitleKeyPackage => 'إضافة مُرحِّل KeyPackage';

  @override
  String get addRelaySheetTitleProfile => 'إضافة مُرحِّل ملف شخصي';

  @override
  String get addRelaySheetHint => 'wss://relay.example.com';

  @override
  String get addRelaySheetPasteTooltip => 'لصق من الحافظة';

  @override
  String get addRelaySheetErrorEmpty => 'أدخل عنوان مُرحِّل.';

  @override
  String get addRelaySheetErrorInsecureScheme =>
      'استخدم wss:// ليكون مرور البيانات إلى هذا المُرحِّل مشفّرًا.';

  @override
  String get addRelaySheetErrorHasCredentials =>
      'يجب ألّا يحتوي عنوان المُرحِّل على بيانات اعتماد.';

  @override
  String get addRelaySheetErrorInvalidFormat =>
      'أدخل عنوان مُرحِّل مثل wss://relay.example.com.';

  @override
  String get avatarSemanticsLabel => 'صورة المستخدم';

  @override
  String avatarSemanticsFor(String initials) {
    return 'لـ $initials';
  }

  @override
  String get avatarSemanticsOnline => 'متصل';

  @override
  String get avatarSemanticsOffline => 'غير متصل';
}
