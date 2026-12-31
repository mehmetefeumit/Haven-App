// ignore: unused_import
import 'package:intl/intl.dart' as intl;
import 'app_localizations.dart';

// ignore_for_file: type=lint

/// The translations for Nepali (`ne`).
class AppLocalizationsNe extends AppLocalizations {
  AppLocalizationsNe([String locale = 'ne']) : super(locale);

  @override
  String get appearanceTitle => 'रूपरंग';

  @override
  String get appearanceThemeHeader => 'थिम';

  @override
  String get appearanceThemeSystem => 'सिस्टम पूर्वनिर्धारित';

  @override
  String get appearanceThemeSystemSubtitle => 'आफ्नो यन्त्रको सेटिङअनुसार';

  @override
  String get appearanceThemeLight => 'उज्यालो';

  @override
  String get appearanceThemeLightSubtitle =>
      'सधैँ उज्यालो थिम प्रयोग गर्नुहोस्';

  @override
  String get appearanceThemeDark => 'अँध्यारो';

  @override
  String get appearanceThemeDarkSubtitle =>
      'सधैँ अँध्यारो थिम प्रयोग गर्नुहोस्';

  @override
  String get appearanceLanguageTitle => 'भाषा';

  @override
  String get languageSystemDefault => 'सिस्टम पूर्वनिर्धारित';

  @override
  String get commonTryAgain => 'फेरि प्रयास गर्नुहोस्';

  @override
  String get commonDismiss => 'बन्द गर्नुहोस्';

  @override
  String get commonSettings => 'सेटिङ';

  @override
  String get commonInvitations => 'निमन्त्रणाहरू';

  @override
  String commonPendingInvitations(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString बाँकी निमन्त्रणा',
      one: '१ बाँकी निमन्त्रणा',
    );
    return '$_temp0';
  }

  @override
  String get commonBack => 'पछाडि';

  @override
  String get commonContinue => 'जारी राख्नुहोस्';

  @override
  String get commonSkip => 'छोड्नुहोस्';

  @override
  String get commonRetry => 'पुनः प्रयास गर्नुहोस्';

  @override
  String onboardingStepOf(int current, int total) {
    final intl.NumberFormat currentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String currentString = currentNumberFormat.format(current);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'चरण $currentString / $totalString';
  }

  @override
  String get onboardingAppName => 'Haven';

  @override
  String get onboardingWelcomeHeadline =>
      'गोप्य र सेन्सरशिप-प्रतिरोधी स्थान साझेदारी।';

  @override
  String get onboardingWelcomeCta => 'सुरु गर्नुहोस्';

  @override
  String get onboardingValueProp1Title =>
      'तपाईंका सर्कलले मात्र तपाईंलाई देख्न सक्छन्';

  @override
  String get onboardingValueProp2Title => 'कसैले पनि यसलाई बन्द गर्न सक्दैन';

  @override
  String get onboardingValueProp3Title => 'खाता आवश्यक छैन';

  @override
  String get onboardingValueProp1Summary =>
      'तपाईंको यन्त्रमै इन्क्रिप्ट हुन्छ, त्यसैले तपाईंले छानेका सर्कलहरूले मात्र पढ्न सक्छन्। यसलाई बोक्ने रिलेहरूले पनि पढ्न सक्दैनन्।';

  @override
  String get onboardingValueProp2Summary =>
      'कुनै केन्द्रीय सर्भर छैन। यो स्वतन्त्र रिलेहरूमा चल्छ। धेरै मानिसले ती चलाउँछन्, त्यसैले कुनै एउटा कम्पनीले यसलाई बन्द गर्न सक्दैन।';

  @override
  String get onboardingValueProp3Summary =>
      'इमेल, फोन वा साइन-अप छैन। तपाईंको गोप्य कुञ्जी कहिल्यै फोनबाट बाहिर जाँदैन। Haven ले छानेको अज्ञात नाम राख्नुहोस्, वा आफ्नै नाम छान्नुहोस्।';

  @override
  String get onboardingCreateIdentityTitle => 'आफ्नो परिचय बनाउनुहोस्';

  @override
  String get onboardingCreateIdentityCta => 'मेरो परिचय बनाउनुहोस्';

  @override
  String get onboardingCreateIdentityLoading => 'तयारी गर्दै…';

  @override
  String get onboardingFinishingSetup => 'सेटअप पूरा गर्दै…';

  @override
  String get onboardingFinishSetupError =>
      'तपाईंको खाता सेटअप पूरा गर्न सकिएन। आफ्नो जडान जाँचेर फेरि प्रयास गर्नुहोस्।';

  @override
  String get onboardingFinishSetupClockError =>
      'तपाईंको खाता सेटअप पूरा गर्न सकिएन, किनभने यो फोनको समय रिलेहरूले अस्वीकार गर्छन्। सिस्टम सेटिङमा मिति र समय स्वतः सेट गर्ने सुविधा सक्रिय गर्नुहोस्, त्यसपछि फेरि प्रयास गर्नुहोस्।';

  @override
  String get onboardingCreateIdentityImportPrompt => 'पहिल्यै कुञ्जी छ?';

  @override
  String get onboardingCreateIdentityImportLink =>
      'बरु त्यसैलाई आयात गर्नुहोस्';

  @override
  String get onboardingCreateIdentityError =>
      'तपाईंको परिचय बनाउँदा केही गडबड भयो। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get onboardingImportTitle => 'आफ्नो विद्यमान कुञ्जी आयात गर्नुहोस्';

  @override
  String get onboardingImportBody =>
      'अर्को Haven-अनुकूल एपबाट ब्याकअप गरेको गोप्य कुञ्जी टाँस्नुहोस्।';

  @override
  String get onboardingImportHint => 'nsec1…';

  @override
  String get onboardingImportCta => 'आयात गर्नुहोस्';

  @override
  String get onboardingImportLoading => 'आयात गर्दै…';

  @override
  String get onboardingImportInvalid =>
      'यो वैध गोप्य कुञ्जी जस्तो देखिँदैन। कृपया जाँचेर फेरि प्रयास गर्नुहोस्।';

  @override
  String get onboardingImportError =>
      'हामी त्यो कुञ्जी आयात गर्न सकेनौं। कृपया जाँचेर फेरि प्रयास गर्नुहोस्।';

  @override
  String get onboardingDisplayNameHint => 'जस्तै, Alex';

  @override
  String get onboardingDisplayNameError =>
      'त्यो नाम सुरक्षित गर्न सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get onboardingPhotoNotSaved =>
      'तपाईंको फोटो सुरक्षित गर्न सकिएन। तपाईं यसलाई पछि सेटिङमा गई परिचयमा थप्न सक्नुहुन्छ।';

  @override
  String get onboardingAddPhotoOptional => 'फोटो थप्नुहोस् (वैकल्पिक)';

  @override
  String get commonCancel => 'रद्द गर्नुहोस्';

  @override
  String get commonOpenSettings => 'सेटिङ खोल्नुहोस्';

  @override
  String get settingsTitle => 'सेटिङ';

  @override
  String get settingsIdentityTitle => 'परिचय';

  @override
  String get settingsRelaysTitle => 'रिलेहरू';

  @override
  String get settingsLocationTitle => 'स्थान';

  @override
  String get settingsLocationSubtitleOn => 'पृष्ठभूमि साझेदारी सक्रिय छ';

  @override
  String get settingsLocationSubtitleOff => 'Haven खुला रहेको बेला मात्र';

  @override
  String get settingsMapStyleTitle => 'नक्सा शैली';

  @override
  String get settingsAboutTitle => 'बारेमा';

  @override
  String get diagnosticReportTitle => 'निदान रिपोर्ट';

  @override
  String get diagnosticReportIntro =>
      'यो यन्त्रमा साझेदारी, निमन्त्रणाहरू र रिलेहरू कसरी चलिरहेका छन् भन्ने छोटो सारांश, जुन तपाईं समस्या रिपोर्टमा थप्न सक्नुहुन्छ। रिपोर्टचाहिँ अङ्ग्रेजीमै छ, ताकि Haven टोलीले यसलाई पढ्न सकोस्।';

  @override
  String get diagnosticReportPrivacy =>
      'रिपोर्टमा कुनै नाम, स्थान, कुञ्जी वा रिले ठेगाना हुँदैन। Haven ले यसलाई कहिल्यै कतै पठाउँदैन — कसले देख्ने भन्ने तपाईं आफैँ छान्नुहुन्छ।';

  @override
  String get diagnosticReportBuilding => 'रिपोर्ट तयार गर्दै';

  @override
  String get diagnosticReportCopy => 'रिपोर्ट प्रतिलिपि गर्नुहोस्';

  @override
  String get diagnosticReportCopied => 'रिपोर्ट प्रतिलिपि गरियो';

  @override
  String get settingsDebugOverlayTitle => 'डिबग लग ओभरले';

  @override
  String get settingsDebugOverlaySubtitle => 'स्क्रिनमा लग आउटपुट देखाउनुहोस्';

  @override
  String get relaySettingsTitle => 'रिलेहरू';

  @override
  String get relaySettingsNoIdentityTitle => 'परिचय छैन';

  @override
  String get relaySettingsNoIdentityMessage =>
      'रिलेहरू व्यवस्थापन गर्न पहिले एउटा परिचय बनाउनुहोस्।';

  @override
  String get relaySettingsLoadIdentityError => 'परिचय लोड गर्न सकिएन।';

  @override
  String get relaySettingsInboxTitle => 'मेरा इनबक्स रिलेहरू';

  @override
  String get relaySettingsKeyPackageTitle => 'मेरा KeyPackage रिलेहरू';

  @override
  String get relaySettingsProfileTitle => 'मेरा प्रोफाइल रिलेहरू';

  @override
  String get relaySettingsProfileUnderflowTitle => 'प्रोफाइल खोजी रोकिएको छ';

  @override
  String get relaySettingsProfileUnderflowMessage =>
      'प्रोफाइल रिलेहरू धेरै थोरै बाँकी छन्, त्यसैले सदस्यहरूका नाम र फोटो अपडेट हुन छाड्नेछन्।';

  @override
  String get relaySettingsProfileUnderflowRestoreButton =>
      'पूर्वनिर्धारित प्रोफाइल रिले फर्काउनुहोस्';

  @override
  String get relaySettingsLoadRelaysError => 'रिलेहरू लोड गर्न सकिएन।';

  @override
  String get relaySettingsAddRelay => 'रिले थप्नुहोस्';

  @override
  String get relaySettingsRestoreDefaults =>
      'पूर्वनिर्धारित रिलेहरू पुनर्स्थापना गर्नुहोस्';

  @override
  String get relaySettingsAddRelayError => 'रिले थप्न सकिएन।';

  @override
  String get relaySettingsRemoveRelayError => 'रिले हटाउन सकिएन।';

  @override
  String get relaySettingsRestoreTitle =>
      'पूर्वनिर्धारित रिलेहरू पुनर्स्थापना गर्ने?';

  @override
  String relaySettingsRestoreBody(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'तपाईंका हालका $countString रिले Haven को पूर्वनिर्धारितले प्रतिस्थापन हुनेछन्। यो पूर्ववत् गर्न सकिँदैन।',
      one:
          'तपाईंको हालको १ रिले Haven को पूर्वनिर्धारितले प्रतिस्थापन हुनेछ। यो पूर्ववत् गर्न सकिँदैन।',
    );
    return '$_temp0';
  }

  @override
  String get relaySettingsRestoreConfirm => 'पुनर्स्थापना';

  @override
  String get relaySettingsRestoreSuccess => 'पूर्वनिर्धारित पुनर्स्थापना भयो।';

  @override
  String get relaySettingsRestoreError =>
      'पूर्वनिर्धारित पुनर्स्थापना गर्न सकिएन।';

  @override
  String relaySettingsRemoveTooltip(String url) {
    return '$url हटाउनुहोस्';
  }

  @override
  String get relaySettingsStatusChecking => 'जाँच्दै';

  @override
  String relaySettingsKindLine(String kind, String status) {
    return '$kind: $status';
  }

  @override
  String get relaySettingsKindKeyPackage => 'KeyPackage';

  @override
  String get relaySettingsKindRelayList => 'रिले सूची';

  @override
  String get relaySettingsKindInboxList => 'इनबक्स सूची';

  @override
  String get relaySettingsPresencePublished => 'प्रकाशित';

  @override
  String get relaySettingsPresenceMissing => 'छैन';

  @override
  String get relaySettingsPresenceOutdated => 'पुरानो संस्करण';

  @override
  String get relaySettingsLookupTitle => 'खोजी रिलेहरू';

  @override
  String get relaySettingsPublishingHeld =>
      'रिले सेटिङहरूबारेको सूचनाबाट तपाईं अगाडि नबढेसम्म Haven ले तपाईंका रिले सेटिङहरू वा निमन्त्रणा कुञ्जी प्रकाशित गर्दैन';

  @override
  String get relaySettingsStatusNotChecked => 'जाँचिएको छैन';

  @override
  String get relaySettingsPresencePublishing => 'प्रकाशित गर्दै…';

  @override
  String get relaySettingsPresenceRefused => 'रिलेले अस्वीकार गर्‍यो';

  @override
  String get relaySettingsPresenceUnconfirmed => 'रिलेले पुष्टि गरेन';

  @override
  String get relaySettingsPresenceNoAnswer => 'जाँच्न सकिएन';

  @override
  String get relaySettingsPresenceHeld => 'रोकिएको';

  @override
  String relaySettingsInfoTooltip(String section) {
    return '$section बारे जानकारी';
  }

  @override
  String get relaySettingsInboxInfoWhat =>
      'कसैले तपाईंलाई कुनै सर्कलमा निमन्त्रणा गर्दा, त्यो निमन्त्रणा यी रिलेहरूमा आइपुग्छ। रिलेहरू सन्देश अगाडि पुर्‍याउने स्वतन्त्र सर्भरहरू हुन्। नयाँ निमन्त्रणा आए कि आएनन् भनेर Haven ले यी रिलेहरू जाँच्छ।';

  @override
  String get relaySettingsInboxInfoKeeps =>
      'Haven ले तपाईंको इनबक्स सूची यहाँ राख्छ। यो तपाईंको इनबक्स कुन-कुन रिले हुन् भनेर बताउने एउटा छोटो सार्वजनिक टिपोट हो, जसले गर्दा मानिसहरूलाई निमन्त्रणा कहाँ पठाउने भन्ने थाहा हुन्छ। यसको एउटा प्रतिलिपि यही पृष्ठमा तल रहेका खोजी रिलेहरूमा पनि जान्छ। निमन्त्रणाहरू यसरी सिल गरिन्छन् कि तिनलाई तपाईं मात्र खोल्न सक्नुहुन्छ।';

  @override
  String get relaySettingsInboxInfoMissing =>
      'Haven प्रयोग गर्ने मानिसहरूले तपाईंको इनबक्स सूची खोजी रिलेहरूमा खोज्छन्, र अन्य एपहरूले यसलाई तपाईंका आफ्नै रिलेहरूमा खोज्न सक्छन्, त्यसैले Haven ले दुवै ठाउँमा यसको प्रतिलिपि राख्छ। हरेक पङ्क्तिले त्यो रिलेमा हालको संस्करण छ कि छैन भनेर देखाउँछ।';

  @override
  String get relaySettingsInboxInfoActions =>
      'तपाईं आफूले भरोसा गर्ने रिलेहरू थप्न र अब नचाहेका रिलेहरू हटाउन सक्नुहुन्छ। यो सूचीको अन्तिम रिले हटाउन Haven ले दिँदैन। यो सूचीका सबै रिले सार्वजनिक छन्: तपाईंको इनबक्स सूचीमा जो कसैले पनि ती देख्न सक्छ। तपाईंले कुनै रिले हटाउँदा, Haven ले त्यस रिलेलाई तपाईंको पुरानो सूची मेटाउन अनुरोध गर्छ।';

  @override
  String get relaySettingsInboxInfoTechnical =>
      'प्राविधिक कुरामा रुचि हुनेहरूका लागि: तपाईंको इनबक्स सूची kind 10050 को Nostr इभेन्ट हो, र निमन्त्रणाहरू kind 1059 का गिफ्ट-र्‍याप गरिएका इभेन्टका रूपमा आइपुग्छन्।';

  @override
  String get relaySettingsKeyPackageInfoWhat =>
      'तपाईंलाई कुनै सर्कलमा थप्न, निमन्त्रणा गर्ने व्यक्तिलाई तपाईंको निमन्त्रणा कुञ्जी चाहिन्छ, जसलाई KeyPackage भनिन्छ। तपाईंको फोन बन्द भएको बेलामा पनि मानिसहरूले तपाईंलाई निमन्त्रणा गर्न सकून् भनेर Haven ले यसलाई यी रिलेहरूमा राख्छ।';

  @override
  String get relaySettingsKeyPackageInfoKeeps =>
      'Haven ले यहाँ दुई कुरा राख्छ: तपाईंको KeyPackage, र तपाईंको रिले सूची, जुन तपाईंको KeyPackage कुन-कुन रिलेमा छ भनेर बताउने एउटा छोटो सार्वजनिक टिपोट हो। रिले सूचीको एउटा प्रतिलिपि खोजी रिलेहरूमा पनि जान्छ। तपाईंको KeyPackage यो सूचीका रिलेहरूमा मात्र जान्छ। यो प्रयोग भइसकेपछि Haven ले यसको सट्टा नयाँ KeyPackage राख्छ, र समय-समयमा यसलाई नवीकरण पनि गर्छ।';

  @override
  String get relaySettingsKeyPackageInfoMissing =>
      'हरेक पङ्क्तिले त्यो रिलेमा तपाईंको हालको KeyPackage र रिले सूची छ कि छैन भनेर देखाउँछ। कुनै रिलेमा तपाईंको KeyPackage छैन भने, वा Haven ले बदलिसकेको पुरानो KeyPackage छ भने, त्यहाँ यसलाई खोज्ने मानिसहरूले तपाईंलाई निमन्त्रणा गर्न नसक्न पनि सक्छन्।';

  @override
  String get relaySettingsKeyPackageInfoActions =>
      'तपाईं रिलेहरू थप्न वा हटाउन सक्नुहुन्छ। यो सूचीको अन्तिम रिले हटाउन Haven ले दिँदैन। यो सूचीका सबै रिले सार्वजनिक छन्: तपाईंको रिले सूचीमा जो कसैले पनि ती देख्न सक्छ। तपाईंले कुनै रिले हटाउँदा, Haven ले त्यस रिलेलाई तपाईंको पुरानो रिले सूची मेटाउन अनुरोध गर्छ।';

  @override
  String get relaySettingsKeyPackageInfoTechnical =>
      'प्राविधिक कुरामा रुचि हुनेहरूका लागि: KeyPackage kind 30443 को Marmot इभेन्ट हो, र रिले सूची kind 10002 को NIP-65 इभेन्ट हो।';

  @override
  String get relaySettingsProfileInfoWhat =>
      'तपाईंले नाम वा फोटो सुरक्षित गर्दा, Haven ले तपाईंको सार्वजनिक प्रोफाइल यी रिलेहरूमा पठाउँछ। Haven ले अन्य सदस्यहरूका नाम र फोटो पनि यहीँ खोज्छ।';

  @override
  String get relaySettingsProfileInfoKeeps =>
      'यी रिलेहरूमा जो कसैले पनि तपाईंको प्रोफाइल खोजेर हेर्न सक्छ। तपाईंको फोटो चाहिँ छुट्टै फोटो सर्भरमा राखिन्छ, र तपाईंको प्रोफाइलमा त्यसको वेब ठेगाना हुन्छ।';

  @override
  String get relaySettingsProfileInfoPrivacy =>
      'Haven ले तपाईंको प्रोफाइल यी रिलेहरूमा मात्र पठाउँछ, र यिनलाई तपाईंका निमन्त्रणा बोक्ने रिलेहरूबाट अलग राख्छ। तपाईंको प्रोफाइल सार्वजनिक भएकाले, अन्य एपहरूले यसलाई अन्यत्र प्रतिलिपि गर्न सक्छन्। Haven ले यो सूची तपाईंको फोनमै राख्छ र यसलाई कहिल्यै प्रकाशित गर्दैन। यहाँको कुनै रिलेले तपाईंको अन्य Haven ट्राफिक पनि बोक्छ भने, त्यसमा चेतावनी चिन्ह देखाइन्छ।';

  @override
  String get relaySettingsProfileInfoActions =>
      'तपाईं रिलेहरू थप्न सक्नुहुन्छ। Haven मा पहिल्यै समावेश प्रोफाइल रिलेहरू हटाउन सकिँदैन, किनकि Haven ले तिनलाई सधैँ फेरि थपिदिन्छ। यो खण्डमा रिलेहरूका लागि कुनै चिन्ह देखाइँदैन; तपाईंले सुरक्षित गरेको प्रोफाइल तपाईंको परिचय पृष्ठमा देखिन्छ।';

  @override
  String get relaySettingsProfileInfoTechnical =>
      'प्राविधिक कुरामा रुचि हुनेहरूका लागि: तपाईंको प्रोफाइल kind 0 को Nostr इभेन्ट हो, र फोटो Blossom सर्भरमा राखिन्छ।';

  @override
  String get relaySettingsLookupInfoWhat =>
      'खोजी रिलेहरू भनेका सुपरिचित सार्वजनिक रिलेहरू हुन्, जहाँ कुनै व्यक्तिको खाता मात्र थाहा हुँदा एपहरूले त्यो व्यक्तिका रिलेहरू खोज्छन्। Haven ले यिनलाई छानेको हो, र Haven प्रयोग गर्ने सबैका लागि यी उही हुन्। तपाईंले निमन्त्रणा गर्ने मानिसहरूलाई फेला पार्न पनि Haven ले यिनै रिलेहरू प्रयोग गर्छ।';

  @override
  String get relaySettingsLookupInfoKeeps =>
      'तपाईंको खाता मात्र थाहा भएको व्यक्तिले पनि तपाईंलाई निमन्त्रणा गर्न सकोस् भनेर, Haven ले तपाईंको इनबक्स सूची र रिले सूची कुनै परिवर्तन नगरी यहाँ प्रतिलिपि गर्छ। ती सूचीहरूमा कुनै निजी रिलेको नाम छ भने, त्यो नाम यहाँ पनि देखिन्छ। यस भूमिकामा, Haven ले यहाँ ती दुई सूची मात्र प्रतिलिपि गर्छ। केही खोजी रिलेहरू Haven का पूर्वनिर्धारित इनबक्स र KeyPackage रिले पनि हुन्; ती तपाईंका सूचीहरूमा रहेसम्म, ती खण्डहरूमा बताइएका कुराहरू पनि तिनमा रहन्छन्।';

  @override
  String get relaySettingsLookupInfoMissing =>
      'हरेक पङ्क्तिले त्यो रिलेमा दुवै सूचीको हालको संस्करण छ कि छैन भनेर देखाउँछ। कुनै खोजी रिलेमा ती सूची छैनन् वा पुराना संस्करण छन् भने, त्यहाँ खोज्ने मानिसहरूले तपाईंलाई फेला पार्न नसक्न पनि सक्छन्। एउटै रिले एकभन्दा बढी खण्डमा देखिन सक्छ; हरेक खण्डले त्यो भूमिकालाई चाहिने कुरा मात्र देखाउँछ।';

  @override
  String get relaySettingsLookupInfoActions =>
      'यो सूची Haven मै समावेश गरिएको छ, त्यसैले तपाईं यसलाई यहाँ बदल्न सक्नुहुन्न। माथिका इनबक्स र KeyPackage सूचीहरू तपाईंको नियन्त्रणमा छन्।';

  @override
  String get relaySettingsLookupInfoTechnical =>
      'प्राविधिक कुरामा रुचि हुनेहरूका लागि: Haven ले तपाईंका kind 10050 र kind 10002 इभेन्टहरू यी रिलेहरूमा प्रतिलिपि गर्छ; kind 30443 तपाईंका KeyPackage रिलेहरूमा मात्र जान्छ।';

  @override
  String get relaySettingsLegendTitle => 'चिन्हहरूको अर्थ';

  @override
  String get relaySettingsLegendCurrent =>
      'प्रकाशित: यो रिलेमा हालको संस्करण छ।';

  @override
  String get relaySettingsLegendPublishing =>
      'प्रकाशित गर्दै: Haven ले यो पठाइसकेको छ र रिलेले पुष्टि गर्ने प्रतीक्षा गर्दै छ।';

  @override
  String get relaySettingsLegendChecking =>
      'जाँच्दै, वा अहिलेसम्म जाँचिएको छैन: Haven ले रिलेसँग त्यसमा के-के छ भनेर सोध्दै छ, वा अहिलेसम्म सोधेको छैन।';

  @override
  String get relaySettingsLegendNotOnRelay =>
      'यो रिलेमा अहिलेसम्म छैन: यो छँदै छैन, यसको पुरानो संस्करण छ, रिलेले यसलाई अस्वीकार गर्‍यो, वा रिलेले पुष्टि गरेन। कुन कारण हो हेर्न चिन्हमा ट्याप गर्नुहोस्। Haven ले सुरु हुँदा हरेक पटक जाँच गर्छ। Haven खुला रहेको बेला, यसले तपाईंको KeyPackage का लागि करिब हरेक १० मिनेटमा र तपाईंका सूचीहरूका लागि करिब हरेक ३० मिनेटमा पनि जाँच गर्छ। त्यो रिलेलाई अझै चाहिन्छ भने, Haven ले फेरि पठाउँछ। कुनै रिलेले तपाईंको KeyPackage अस्वीकार गर्‍यो वा पुष्टि गरेन भने, Haven ले त्यो फेरि पठाउनुअघि अझ लामो समय पर्खन सक्छ। Haven लाई साझेदारी आफैँ फेरि सुरु गर्ने अनुमति छ भने, Haven ले तपाईंको KeyPackage पृष्ठभूमिमा पनि पठाउन सक्छ। तपाईंका कुनै रिलेमा यो चिन्ह देखिइरहन्छ भने, तपाईं त्यसको सट्टा अर्को रिले राख्न सक्नुहुन्छ।';

  @override
  String get relaySettingsLegendKeyPackageClock =>
      'तपाईंको KeyPackage बन्दा यो फोनको घडी वास्तविक समयभन्दा अगाडि थियो भने, सुरुमा अरूले तपाईंलाई निमन्त्रणा गर्न नसक्न पनि सक्छन्। तपाईंको KeyPackage प्रकाशित देखिएको ठाउँमा पनि यस्तो हुन सक्छ। KeyPackage बन्दा यो फोनले जुन समय देखाएको थियो, वास्तविक समय त्यहाँ नपुगुन्जेल तिनीहरूले पर्खनुपर्ने हुन सक्छ।';

  @override
  String get relaySettingsLegendNoAnswer =>
      'जाँच्न सकिएन: रिलेले जवाफ दिएन, सायद तपाईं अफलाइन हुनुहुन्छ वा रिले चलिरहेको छैन। Haven ले अर्को जाँचमा फेरि सोध्छ।';

  @override
  String get relaySettingsLegendHeld =>
      'रोकिएको: Haven ले अहिलेलाई यो प्रकाशित गरिरहेको छैन। किन भन्ने कुरा यो पृष्ठको एउटा टिपोटमा लेखिएको छ।';

  @override
  String get relaySettingsHeldNoRelays =>
      'माथिको जुन सूचीमा कुनै रिले छैन, त्यो सूची प्रकाशित गर्ने ठाउँ Haven सँग छैन। फेरि प्रकाशित गर्न, हरेक खाली सूचीमा पूर्वनिर्धारित रिलेहरू पुनर्स्थापना गर्नुहोस्।';

  @override
  String get relaySettingsHeldNotYetPublished =>
      'Haven ले तपाईंका रिले सूचीहरूमध्ये एउटा अहिलेसम्म प्रकाशित गरेको छैन। अर्को जाँचमा यसले त्यो प्रकाशित गर्छ।';

  @override
  String relaySettingsCheckSettled(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'रिले जाँच सकियो। $count रिले अद्यावधिक छन् भन्ने पुष्टि भएको छैन।',
      one: 'रिले जाँच सकियो। एउटा रिले अद्यावधिक छ भन्ने पुष्टि भएको छैन।',
      zero: 'रिले जाँच सकियो। सबै कुरा अद्यावधिक छ।',
    );
    return '$_temp0';
  }

  @override
  String relaySettingsAddedRelayUpToDate(String relay) {
    return '$relay अद्यावधिक छ।';
  }

  @override
  String relaySettingsAddedRelayNotUpToDate(String relay) {
    return '$relay अद्यावधिक छ भन्ने पुष्टि भएको छैन। किन भन्ने कुरा यसको पङ्क्तिमा देखाइएको छ।';
  }

  @override
  String get relaySettingsEmptyTitle => 'कुनै रिले कन्फिगर गरिएको छैन';

  @override
  String get relaySettingsEmptyMessage =>
      'अरूले तपाईंकहाँ पुग्न सकून् भनेर तपाईंलाई कम्तीमा एउटा रिले चाहिन्छ। Haven को पूर्वनिर्धारित पुनर्स्थापना गर्न तल ट्याप गर्नुहोस्।';

  @override
  String get relaySettingsProfileContaminationTooltip =>
      'Haven को अन्य ट्राफिक पनि यसैबाट जान्छ';

  @override
  String relaySettingsProfileContaminationSemantics(String url) {
    return 'चेतावनी: $url बाट तपाईंको अन्य Haven ट्राफिक पनि जान्छ, जसले गर्दा यो रिलेले तपाईंको प्रोफाइललाई त्यो ट्राफिकसँग जोड्न सक्छ';
  }

  @override
  String get relaySettingsInboxRefused =>
      'यो रिलेले Haven लाई तपाईंका निमन्त्रणाहरू पढ्न दिएन। यसलाई हटाउनुहोस्, वा अर्को रिले थप्नुहोस्।';

  @override
  String get relaySettingsInboxRefusedTooltip =>
      'Haven लाई निमन्त्रणाहरू पढ्न दिएन';

  @override
  String relaySettingsInboxRefusedSemantics(String url) {
    return 'चेतावनी: $url ले Haven लाई तपाईंका निमन्त्रणाहरू पढ्न दिएन';
  }

  @override
  String get relaySettingsInboxAllRefusedTitle =>
      'कुनै पनि इनबक्स रिलेले Haven लाई तपाईंका निमन्त्रणाहरू पढ्न दिएन';

  @override
  String get relaySettingsInboxAllRefusedMessage =>
      'तपाईंका इनबक्स रिलेमध्ये कुनै एउटाले Haven लाई तपाईंका निमन्त्रणाहरू पढ्न नदिएसम्म, ती तपाईंकहाँ पुग्दैनन्। पूर्वनिर्धारित रिलेहरू पुनर्स्थापना गर्नुहोस्, वा अर्को रिले थप्नुहोस्।';

  @override
  String get locationSettingsTitle => 'स्थान';

  @override
  String get locationSettingsDisabledSnack =>
      'पृष्ठभूमि साझेदारी निष्क्रिय गरियो';

  @override
  String get locationSettingsEnabledSnack => 'पृष्ठभूमि साझेदारी सक्रिय गरियो';

  @override
  String get locationSettingsNotificationDeniedSnack =>
      'पृष्ठभूमि साझेदारीलाई Android ले चालु राखोस् भनेर सूचना चाहिन्छ। अहिलेलाई यो निष्क्रिय छ। यसलाई सक्रिय गर्न Haven का लागि सूचनाहरूलाई अनुमति दिनुहोस्।';

  @override
  String get locationSettingsBatteryOptSnack =>
      'सक्रिय। केही फोनमा ब्याट्री अप्टिमाइजेसनले साझेदारी रोक्न सक्छ। भरपर्दो राख्न Haven लाई ब्याट्री अप्टिमाइजेसनबाट छुट दिनुहोस्।';

  @override
  String get locationSettingsBatteryOptNote =>
      'Haven का लागि ब्याट्री अप्टिमाइजेसन अझै सक्रिय छ। केही फोनले कुनै चेतावनी नदिई पृष्ठभूमि साझेदारी रोक्न यसैको प्रयोग गर्छन्। साझेदारी भरपर्दो राख्न Haven लाई यसबाट छुट दिनुहोस्।';

  @override
  String get locationSettingsAndroidBackgroundRestrictedNote =>
      'Android ले पृष्ठभूमिमा Haven को ब्याट्री प्रयोग सीमित गरिरहेको छ, त्यसैले साझेदारी रोकिन सक्छ र आफैँ फेरि सुरु नहुन पनि सक्छ। तपाईं यसलाई Haven को एप सेटिङमा \'ब्याट्री\' अन्तर्गत परिवर्तन गर्न सक्नुहुन्छ।';

  @override
  String get locationSettingsIosBackgroundRefreshNote =>
      'Haven का लागि \'Background App Refresh\' (पृष्ठभूमि एप रिफ्रेस) बन्द छ, त्यसैले Haven बन्द भएपछि iOS ले यसलाई पृष्ठभूमिमा फेरि सुरु नगर्न सक्छ।';

  @override
  String get locationSettingsIosLowPowerNote =>
      '\'Low Power Mode\' (कम पावर मोड) सक्रिय छ। यसले \'Background App Refresh\' लाई रोक्छ, त्यसैले \'Low Power Mode\' बन्द नभएसम्म iOS ले Haven लाई पृष्ठभूमिमा फेरि सुरु नगर्न सक्छ।';

  @override
  String get locationSettingsErrorSnack => 'केही गडबड भयो';

  @override
  String get locationSettingsIntro =>
      'एप खुला रहेको बेला Haven ले तपाईंको स्थान तपाईंका सर्कलसँग साझा गर्छ। यसलाई सक्रिय गर्नुभयो भने Haven पृष्ठभूमिमा हुँदा पनि तपाईंका सर्कलले यो देखिरहन्छन्। Haven लाई स्वाइप गरेर हटाउँदा यो सेटिङ बन्द हुँदैन; तलको स्विचले मात्र यसलाई बन्द गर्छ।';

  @override
  String get locationSettingsIntroAndroid =>
      'Haven लाई स्वाइप गरेर हटाउँदा पनि साझेदारी चलिरहन्छ। फोन सामान्य तरिकाले पुनः सुरु भएपछि वा Haven अपडेट भएपछि, Haven लाई तपाईंको स्थान सधैँ प्रयोग गर्ने अनुमति छ भने साझेदारी आफैँ फेरि सुरु हुन्छ (Android १० वा त्योभन्दा पुरानोमा, Haven लाई तपाईंको स्थान प्रयोग गर्ने कुनै पनि अनुमति छ भने)। त्यो अनुमति छैन भने, अथवा फोन अचानक बन्द भयो वा क्र्यास भयो भने, साझेदारी रोकिएकै रहन्छ र Haven ले एउटा सूचना देखाउँछ, जसमा ट्याप गरेर तपाईं साझेदारी फेरि सुरु गर्न सक्नुहुन्छ। Haven ले यो सूचना हरेक कारणका लागि एक पटक मात्र देखाउँछ, हरेक पटक होइन। तपाईंले Android को \'रोक्नुहोस्\' (Stop) वा \'जबरजस्ती रोक्नुहोस्\' (Force stop) बटनले Haven लाई रोक्नुभयो भने, तपाईंले Haven नखोलेसम्म साझेदारी रोकिएकै रहन्छ।';

  @override
  String get locationSettingsIntroAndroidNoUpdateResume =>
      'Haven लाई स्वाइप गरेर हटाउँदा पनि साझेदारी चलिरहन्छ। फोन सामान्य तरिकाले पुनः सुरु भएपछि, Haven लाई तपाईंको स्थान सधैँ प्रयोग गर्ने अनुमति छ भने साझेदारी आफैँ फेरि सुरु हुन्छ। त्यो अनुमति छैन भने, Haven अपडेट भयो भने, अथवा फोन अचानक बन्द भयो वा क्र्यास भयो भने, साझेदारी रोकिएकै रहन्छ र Haven ले एउटा सूचना देखाउँछ, जसमा ट्याप गरेर तपाईं साझेदारी फेरि सुरु गर्न सक्नुहुन्छ। Haven ले यो सूचना हरेक कारणका लागि एक पटक मात्र देखाउँछ, हरेक पटक होइन। तपाईंले Android को \'रोक्नुहोस्\' (Stop) वा \'जबरजस्ती रोक्नुहोस्\' (Force stop) बटनले Haven लाई रोक्नुभयो भने, तपाईंले Haven नखोलेसम्म साझेदारी रोकिएकै रहन्छ।';

  @override
  String get locationSettingsIntroIos =>
      'स्थान \'Always\' (सधैँ) मा सेट छ भने, Haven बन्द भएपछि तपाईं आफ्नो ठाउँबाट नसर्नुभए पनि साझेदारी आफैँ फेरि सुरु हुन सक्छ; यो कहिले हुने भन्ने iOS ले नै निर्णय गर्छ, त्यसैले यसको ग्यारेन्टी छैन। तपाईं केही सय मिटर सरिसकेपछि iOS ले Haven लाई जगाउन सक्छ, र iOS ले पृष्ठभूमिमा एपहरू ताजा गर्दा पनि यसो गर्न सक्छ। तपाईंले Haven लाई स्वाइप गरेर बन्द गर्नुभयो भने पनि साझेदारी आफैँ फेरि सुरु हुन सक्छ, तर iOS ले प्रायः तपाईं केही सय मिटर नसरेसम्म पर्खन्छ। फोन पुनः सुरु भएपछि भने, तपाईंले फोन अनलक पनि गरेपछि मात्र यस्तो हुन्छ। \'While Using the App\' (एप प्रयोग गर्दा) मा सेट छ भने, Haven बन्द हुँदा साझेदारी रोकिन्छ, र तपाईंले Haven खोलेपछि फेरि सुरु हुन्छ।';

  @override
  String get locationSettingsToggleTitle => 'पृष्ठभूमिमा साझा गर्नुहोस्';

  @override
  String get locationSettingsToggleSubtitle =>
      'Haven पृष्ठभूमिमा चलिरहँदा पनि साझा गरिरहनुहोस्';

  @override
  String get locationSettingsIosLimitedNote =>
      'तपाईंको हालको अनुमतिमै साझेदारी पृष्ठभूमिमा पनि चलिरहन्छ, र त्यस बेला iOS ले स्क्रिनको सबैभन्दा माथि आफ्नो निलो स्थान पट्टी देखाउँछ। Haven बन्द भयो भने, तपाईंले यसलाई फेरि नखोलेसम्म साझेदारी रोकिन्छ। सेटिङमा Haven का लागि \'Always\' (सधैँ) सेट छ भने, Haven बन्द भएपछि तपाईं आफ्नो ठाउँबाट नसर्नुभए पनि साझेदारी आफैँ फेरि सुरु हुन सक्छ; यो कहिले हुने भन्ने iOS ले नै निर्णय गर्छ। \'Always\' मा भने iOS ले त्यो पट्टीको साटो स्थिति-पट्टीमा आफ्नो स्थान तीर देखाउन सक्छ।';

  @override
  String get locationSettingsResumeConsentNote =>
      'पृष्ठभूमि साझेदारी सक्रिय छ। यो रोकियो भने, जस्तै फोन पुनः सुरु हुँदा, तपाईंले पृष्ठभूमि साझेदारीबारे अपडेट गरिएको जानकारीमा सहमति नजनाएसम्म Haven ले यसलाई आफैँ फेरि सुरु गर्दैन।';

  @override
  String get locationSettingsResumeConsentAction => 'जानकारी हेर्नुहोस्';

  @override
  String locationSettingsAndroidAllTimeNote(String optionLabel) {
    return 'Haven को स्थान अनुमति \'$optionLabel\' मा सेट गरिएको छैन, त्यसैले फोन पुनः सुरु भएपछि वा Haven अपडेट भएपछि साझेदारी आफैँ फेरि सुरु हुँदैन। त्यसपछि तपाईंले Haven नखोलेसम्म साझेदारी रोकिएकै रहन्छ। Haven ले पहिलो पटक मात्र सूचना पठाएर तपाईंलाई सम्झाउँछ।';
  }

  @override
  String get locationSettingsAndroidAllTimeAction => 'अनुमति बदल्नुहोस्';

  @override
  String get locationBackgroundAllTimeOptionFallback => 'सधैँ अनुमति दिनुहोस्';

  @override
  String get locationSettingsAndroidHeader => 'भरपर्दोपनका लागि OS सेटिङ';

  @override
  String get locationSettingsAndroidNotification =>
      'Android ले पृष्ठभूमि सेवालाई जीवित राखोस् भनेर Haven लाई स्थायी सूचना चाहिन्छ। यदि तपाईंले सूचना अनुमति अस्वीकार गर्नुभएको छ भने, सेटिङ खोलेर Haven का लागि सूचनाहरूलाई अनुमति दिनुहोस्।';

  @override
  String get locationSettingsAndroidBattery =>
      'भरपर्दो पृष्ठभूमि साझेदारीका लागि, Haven लाई ब्याट्री अप्टिमाइजेसनबाट पनि छुट दिनुहोस्। सेटिङहरू → एपहरू → Haven → ब्याट्रीमा गएर \'असीमित\' छान्नुहोस् (फोन अङ्ग्रेजीमा छ भने: Settings → Apps → Haven → Battery → Unrestricted)।';

  @override
  String get locationSettingsAndroidVendors =>
      'Samsung यन्त्रमा, Haven लाई \"Sleeping apps\" बाट हटाउनुहोस् (Device care → Battery → Background usage limits)। Xiaomi मा, Haven का लागि Autostart सक्षम गर्नुहोस्।';

  @override
  String get locationSettingsIosGuidance =>
      'पृष्ठभूमि साझेदारी सक्रिय हुँदा, Haven ले स्थानको सत्र चालु राख्छ, ताकि तपाईंका सर्कलले तपाईंलाई देखिरहन सकून्।';

  @override
  String get locationSettingsIosIndicatorArrow =>
      'Haven ले तपाईंको स्थान प्रयोग गरिरहेका बेला iOS ले स्थिति-पट्टीमा आफ्नो स्थान तीर देखाउँछ, र त्यसपछि केही समयसम्म त्यही तीर \"Location Services\" मा Haven कै छेउमा राखिरहन्छ।';

  @override
  String get locationSettingsIosIndicatorBar =>
      'तपाईंको \'सधैँ\' अनुमतिका साथ, Haven ले तपाईंको स्थान प्रयोग गरिरहेका बेला iOS ले स्क्रिनको सबैभन्दा माथि आफ्नो निलो स्थान पट्टी देखाउँछ।';

  @override
  String get locationDisclosureTitle => 'तपाईंको स्थानको साझेदारी';

  @override
  String get locationDisclosureWhy =>
      'Haven ले तपाईंको लाइभ स्थान तपाईंले छानेका सर्कलका मानिसहरूलाई देखाउँछ, र तिनको स्थान तपाईंलाई नक्सामा देखाउँछ। यसका लागि Haven लाई तपाईंको यन्त्रको सटीक स्थान प्रयोग गर्ने अनुमति चाहिन्छ।';

  @override
  String get locationDisclosureHow =>
      'तपाईंको स्थान तपाईंकै यन्त्रमा एन्ड-टु-एन्ड इन्क्रिप्ट हुन्छ, त्यसैले तपाईंले छानेका सर्कलका सदस्यहरूले मात्र यो पढ्न सक्छन् — Haven ले होइन। Haven को आफ्नै कुनै सर्भर छैन: तपाईंका इन्क्रिप्टेड अपडेट अरू मानिसहरूले चलाउने स्वतन्त्र रिलेहरू हुँदै जान्छन्, जसले तपाईंको नेटवर्क ठेगाना त देख्छन् तर तपाईं कहाँ हुनुहुन्छ भन्ने कहिल्यै देख्दैनन्। नक्सा कोर्न तपाईं र तपाईंको सर्कलको वरपरका क्षेत्र Stadia Maps सँग मागिन्छन्, त्यसैले ती क्षेत्र लगभग कहाँ छन् भन्ने Stadia Maps लाई थाहा हुन्छ, तर तपाईंको नाम, तपाईंको कुञ्जी वा तपाईंका सर्कलमा को-को छन् भन्ने कहिल्यै थाहा हुँदैन। Stadia Maps को भनाइअनुसार, उसले व्यक्तिगत जानकारी बेच्दैन वा साट्दैन, तपाईंको यन्त्रमा कुनै कुकी राख्दैन, र सर्भरका लग करिब दुई हप्ता राख्छ — यो उसको आफ्नै नीति हो, जसलाई Haven ले लागू गराउन सक्दैन।';

  @override
  String get locationDisclosureSharing =>
      'Haven खुला रहेसम्म र तपाईं कुनै सर्कलमा हुनुहुँदासम्म तपाईंको स्थान हरेक केही मिनेटमा आफैँ पठाइन्छ। यसलाई रोकेर राख्ने कुनै विकल्प छैन। कुनै सर्कलसँग साझेदारी रोक्न त्यो सर्कल छोड्नुहोस्।';

  @override
  String get locationDisclosureBackgroundAndroid =>
      'यो एपले स्थान डाटा प्रयोग गर्छ, ताकि एप बन्द हुँदा वा प्रयोगमा नहुँदा पनि तपाईंका सर्कलसँग साझेदारी हुन सकोस्।';

  @override
  String get locationDisclosureBackgroundIos =>
      'यो एपले स्थान डाटा प्रयोग गर्छ, ताकि Haven पृष्ठभूमिमा हुँदा र तपाईंले यसलाई प्रयोग नगरिरहेका बेला पनि तपाईंका सर्कलसँग साझेदारी हुन सकोस्। स्थान \'Always\' (सधैँ) मा सेट छ भने, Haven बन्द भएपछि तपाईं आफ्नो ठाउँबाट नसर्नुभए पनि साझेदारी आफैँ फेरि सुरु हुन सक्छ; यो कहिले हुने भन्ने iOS ले नै निर्णय गर्छ, त्यसैले यसको ग्यारेन्टी छैन। तपाईं केही सय मिटर सरिसकेपछि iOS ले Haven लाई जगाउन सक्छ, र iOS ले पृष्ठभूमिमा एपहरू ताजा गर्दा पनि यसो गर्न सक्छ। तपाईंले Haven लाई स्वाइप गरेर बन्द गर्नुभयो भने पनि साझेदारी आफैँ फेरि सुरु हुन सक्छ, तर iOS ले प्रायः तपाईं केही सय मिटर नसरेसम्म पर्खन्छ। फोन पुनः सुरु भएपछि भने, तपाईंले फोन अनलक पनि गरेपछि मात्र यस्तो हुन्छ। \'While Using the App\' (एप प्रयोग गर्दा) मा सेट छ भने, Haven बन्द हुँदा साझेदारी रोकिन्छ, र तपाईंले फेरि नखोलेसम्म रोकिएकै रहन्छ।';

  @override
  String get locationDisclosureManage =>
      'तपाईं पृष्ठभूमि साझेदारी जुनसुकै बेला सेटिङ → स्थानबाट बन्द गर्न सक्नुहुन्छ।';

  @override
  String get locationDisclosureAgree => 'सहमत छु';

  @override
  String get locationDisclosureNotNow => 'अहिले होइन';

  @override
  String get locationDisclosureUpdateLead =>
      'तपाईंले पृष्ठभूमि साझेदारी सक्रिय गरेदेखि यसमा परिवर्तन आएको छ। अब साझेदारी रोकिएपछि, जस्तै फोन पुनः सुरु भएपछि, तल उल्लेख गरिएका अवस्थामा Haven ले यसलाई आफैँ फेरि सुरु गर्न सक्छ। तपाईंले \'अहिले होइन\' छान्नुभयो भने, पृष्ठभूमि साझेदारी पहिलेजस्तै चलिरहन्छ, तर एक पटक रोकिएपछि तपाईंले Haven नखोलेसम्म रोकिएकै रहन्छ।';

  @override
  String locationBackgroundAllTimeStep(String optionLabel) {
    return 'यसपछि, Android ले खोल्ने स्क्रिनमा Haven को स्थान अनुमति \'$optionLabel\' मा सेट गर्नुहोस्, ताकि फोन पुनः सुरु भएपछि, र Android १४ वा त्योभन्दा नयाँमा Haven अपडेट भएपछि पनि, साझेदारी आफैँ फेरि सुरु हुन सकोस्। यसो गर्नुभएन भने, फोन पुनः सुरु नभएसम्म वा Haven अपडेट नभएसम्म साझेदारी चलिरहन्छ, र त्यसपछि तपाईंले Haven नखोलेसम्म रोकिएकै रहन्छ।';
  }

  @override
  String get fgsNotificationSharing =>
      'Haven ले स्थान र सर्कलका अपडेट पठाउँदै र प्राप्त गर्दै छ';

  @override
  String get androidResumeNoticeTitle => 'स्थान साझेदारी रोकिएको छ';

  @override
  String get androidResumeNoticeBody =>
      'Haven खोलेर आफ्ना सर्कलसँग आफ्नो स्थानको साझेदारी फेरि सुरु गर्न ट्याप गर्नुहोस्।';

  @override
  String get androidResumeNoticeChannelName => 'साझेदारीका रिमाइन्डरहरू';

  @override
  String get fgsNotificationPaused =>
      'Haven अहिले रोकिएको छ — साझेदारी फेरि सुरु गर्न एप खोल्नुहोस्';

  @override
  String get fgsNotificationOpen => 'Haven अहिले खुला छ';

  @override
  String get fgsChannelName => 'स्थान साझेदारी';

  @override
  String get fgsChannelDescription =>
      'Haven लाई तपाईंको इन्क्रिप्टेड स्थान पृष्ठभूमिमा साझा गरिरहन दिन्छ।';

  @override
  String get mapStyleTitle => 'नक्सा शैली';

  @override
  String get mapStyleMinimalTitle => 'न्यूनतम';

  @override
  String get mapStyleMinimalSubtitle =>
      'तपाईंको उज्यालो वा अँध्यारो थिमलाई पछ्याउने शान्त, कम-विवरणको क्यानभास';

  @override
  String get mapStyleDetailedTitle => 'विस्तृत';

  @override
  String get mapStyleDetailedSubtitle => 'पूर्ण-रङका सडक, लेबल, र स्थानहरू';

  @override
  String get mapStyleOutdoorsTitle => 'बाहिरी';

  @override
  String get mapStyleOutdoorsSubtitle => 'बाटा र पार्कसहितको छायाँकित भूभाग';

  @override
  String get mapStylePreviewHeader => 'पूर्वावलोकन';

  @override
  String get mapStylePreviewCity => 'सहर';

  @override
  String get mapStylePreviewNature => 'प्रकृति';

  @override
  String mapStylePreviewSemantics(String scene, String style) {
    return 'नक्सा पूर्वावलोकन ($scene): $style';
  }

  @override
  String get aboutTitle => 'बारेमा';

  @override
  String get aboutHeroName => 'Haven';

  @override
  String get aboutHeroTagline => 'गोप्य र सेन्सरशिप-प्रतिरोधी स्थान साझेदारी।';

  @override
  String get aboutLicensesTitle => 'खुला-स्रोत इजाजतपत्र';

  @override
  String get aboutLicensesLegalese => '© 2026 Haven · MIT License';

  @override
  String get aboutReportMapIssue => 'नक्सा समस्या रिपोर्ट गर्नुहोस्';

  @override
  String get aboutSupportOsm => 'OpenStreetMap लाई सहयोग गर्नुहोस्';

  @override
  String get aboutMapAttribution =>
      '© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\nनक्सा डाटा ODbL अन्तर्गत इजाजतपत्र प्राप्त';

  @override
  String get aboutLinkOpenError => 'लिङ्क खोल्न सकिएन';

  @override
  String get aboutFooterLicense => 'MIT License अन्तर्गत इजाजतपत्र प्राप्त';

  @override
  String aboutFooterVersion(String version) {
    return 'संस्करण $version';
  }

  @override
  String get relaySettingsBackendCaption =>
      'Haven को आफ्नै कुनै सर्भर छैन। तपाईंका इन्क्रिप्टेड अपडेट रिले भनिने स्वतन्त्र सर्भरहरूमार्फत जान्छन्, जसले तपाईंको स्थान वा तपाईंका सन्देश पढ्न सक्दैनन्।';

  @override
  String get commonClearAll => 'सबै हटाउनुहोस्';

  @override
  String commonMemberCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString सदस्य',
      one: '१ सदस्य',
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
  String get circlesTitle => 'सर्कलहरू';

  @override
  String get circlesRefreshTooltip => 'सर्कलहरू ताजा गर्नुहोस्';

  @override
  String get circlesRequiresIdentity =>
      'सर्कल बनाउन पहिले परिचय सेटअप आवश्यक छ';

  @override
  String get circlesCreateCta => 'सर्कल बनाउनुहोस्';

  @override
  String get circlesYourCircles => 'तपाईंका सर्कलहरू';

  @override
  String get circlesEmptyTitle => 'अहिलेसम्म कुनै सर्कल छैन';

  @override
  String get circlesEmptyMessage =>
      'विश्वासिला साथी र परिवारसँग आफ्नो स्थान साझा गर्न सुरु गर्न एउटा सर्कल बनाउनुहोस्।';

  @override
  String get circlesSheetEmptyMessage =>
      'विश्वासिला सम्पर्कसँग आफ्नो स्थान साझा गर्न सुरु गर्न एउटा सर्कल बनाउनुहोस्।';

  @override
  String get circlesLoadError => 'सर्कलहरू लोड गर्न सकिएन';

  @override
  String get circlesSelectToView => 'सदस्य हेर्न एउटा सर्कल चयन गर्नुहोस्';

  @override
  String get circlesNoMembers => 'यो सर्कलमा कुनै सदस्य छैन';

  @override
  String get createCircleTitle => 'सदस्य थप्नुहोस्';

  @override
  String createCircleSelectedCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'चयन गरिएको ($countString)';
  }

  @override
  String get createCircleEmptyTitle => 'सर्कल सदस्य थप्नुहोस्';

  @override
  String get createCircleEmptyMessage =>
      'सदस्य थप्न सार्वजनिक कुञ्जीद्वारा खोज्नुहोस् वा तिनको QR कोड स्क्यान गर्नुहोस्।';

  @override
  String get createCircleNoValidMembers => 'निमन्त्रणा गर्न कुनै वैध सदस्य छैन';

  @override
  String get createCircleNoIdInQr =>
      'QR कोडमा कुनै वैध सार्वजनिक कुञ्जी फेला परेन';

  @override
  String get memberLookupNotFound =>
      'यो सार्वजनिक कुञ्जीको कुनै Haven खाता अहिलेसम्म फेला परेन। तिनले भर्खरै Haven सेटअप गरेका हुन् भने, एक मिनेटपछि फेरि प्रयास गर्नुहोस्।';

  @override
  String get memberLookupIncomplete =>
      'यो सार्वजनिक कुञ्जी जाँच्ने काम पूरा गर्न सकिएन। आफ्नो जडान जाँचेर फेरि प्रयास गर्नुहोस्।';

  @override
  String get createCircleSomethingWentWrong => 'केही गडबड भयो';

  @override
  String get nameCircleTitle => 'आफ्नो सर्कललाई नाम दिनुहोस्';

  @override
  String nameCircleMembersToInvite(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString सदस्यलाई निमन्त्रणा गरिनेछ',
      one: '१ सदस्यलाई निमन्त्रणा गरिनेछ',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleNameLabel => 'सर्कलको नाम';

  @override
  String get nameCircleNameHint => 'जस्तै, परिवार, घनिष्ठ साथीहरू';

  @override
  String get nameCircleNameEmptyError => 'कृपया सर्कलको नाम लेख्नुहोस्';

  @override
  String get nameCircleNameTooLongError =>
      'नाम ५० वा त्योभन्दा कम अक्षरको हुनुपर्छ';

  @override
  String get nameCircleSharingInfo =>
      'यस सर्कलका सबैले एकआपसको स्थान, र एकआपसको सार्वजनिक नाम र फोटो देख्न सक्छन्। तपाईंको नाम र फोटो Nostr सञ्जालमा सार्वजनिक हुन्छन्, यस सर्कलभित्र मात्र सीमित हुँदैनन्। यो सर्कल तपाईं भएका अन्य सर्कलहरूबाट अलग रहन्छ, त्यसैले यसका सदस्यले तपाईंका अन्य सर्कल वा तिनमा को छन् भन्ने देख्न सक्दैनन्।';

  @override
  String get nameCircleCreateCta => 'सर्कल बनाउनुहोस्';

  @override
  String get nameCircleStageCreatingGroup => 'सुरक्षित समूह बनाउँदै...';

  @override
  String get nameCircleStageComplete => 'भयो!';

  @override
  String nameCircleProgressSemantics(String stage) {
    return 'बनाउने प्रगति: $stage';
  }

  @override
  String nameCirclePercentComplete(int percent) {
    final intl.NumberFormat percentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String percentString = percentNumberFormat.format(percent);

    return '$percentString प्रतिशत पूरा';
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
          'सर्कल \"$name\" बनाइयो। अहिलेसम्म $totalString मध्ये $sentString निमन्त्रणा पठाइएको छ। Haven ले बाँकी निमन्त्रणा बढीमा चार दिनसम्म पठाइरहन्छ। यो काम Haven खुला रहेको बेला हुन्छ, र Haven लाई साझेदारी आफैँ फेरि सुरु गर्ने अनुमति छ भने पृष्ठभूमिमा पनि हुन्छ। त्यो अवधि सकिँदा पनि सामेल नहुनुभएको कोही हुनुहुन्छ भने, उहाँलाई हटाएर फेरि थप्नुहोस्।',
      one:
          'सर्कल \"$name\" बनाइयो। अहिलेसम्म $totalString मध्ये $sentString निमन्त्रणा पठाइएको छ। Haven ले यसलाई बढीमा चार दिनसम्म पठाइरहन्छ। यो काम Haven खुला रहेको बेला हुन्छ, र Haven लाई साझेदारी आफैँ फेरि सुरु गर्ने अनुमति छ भने पृष्ठभूमिमा पनि हुन्छ। त्यो अवधि सकिँदा पनि ती व्यक्ति सामेल हुनुभएको छैन भने, उहाँलाई हटाएर फेरि थप्नुहोस्।',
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
      other: 'सर्कल \"$name\" बनाइयो! $countString निमन्त्रणा पठाइयो।',
      one: 'सर्कल \"$name\" बनाइयो! १ निमन्त्रणा पठाइयो।',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleIdentityError =>
      'परिचय त्रुटि। कृपया आफ्नो परिचय सेटअप जाँच्नुहोस्।';

  @override
  String get nameCircleCreateError =>
      'सर्कल बनाउन सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String nameCircleRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'तपाईं एकै समयमा $limitString सर्कलमा मात्र रहन सक्नुहुन्छ। नयाँ सर्कलका लागि ठाउँ खाली गर्न कुनै एक सर्कल छोड्नुहोस्।';
  }

  @override
  String get circleCreateRefusedNoLocationRelay =>
      'Haven ले यो सर्कल बनाउन सक्दैन। सर्कलका लागि Haven ले प्रयोग गर्ने हरेक रिले तपाईंका आफ्नै रिले सूचीहरूमा छ, वा पहिले कुनै बेला थियो, त्यसैले तीमध्ये कुनै पनि रिलेमा यो सर्कल चलाउन मिल्दैन।';

  @override
  String get circleCreateRefusedCircleFull =>
      'तपाईंले छान्नुभएका सबैसँग नयाँ सर्कल सुरु गर्न सकिँदैन। केही पनि पठाइएन, र कुनै सर्कल बनाइएन। यसभन्दा कम व्यक्तिसँग सुरु गर्दा मिल्न सक्छ।';

  @override
  String get circleCreateRefusedCircleFullOne =>
      'यस व्यक्तिसँग नयाँ सर्कल सुरु गर्न सकिँदैन। केही पनि पठाइएन, र कुनै सर्कल बनाइएन।';

  @override
  String addMemberTitle(String circleName) {
    return '$circleName मा थप्नुहोस्';
  }

  @override
  String get addMemberInfo =>
      'तिनले स्वीकार गरेपछि त्यही बेलादेखि उताको सबैको स्थान देख्नेछन्, तिनी सामेल हुनुअघि पठाइएको कुनै पनि कुरा देख्दैनन्। यस सर्कलमा पहिले नै रहेका सबैका सार्वजनिक कुञ्जी पनि तिनले देख्नेछन्।';

  @override
  String get addMemberAlreadyInCircle => 'पहिल्यै यो सर्कलमा छन्';

  @override
  String addMemberSendInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'निमन्त्रणाहरू पठाउनुहोस्',
      one: 'निमन्त्रणा पठाउनुहोस्',
    );
    return '$_temp0';
  }

  @override
  String addMemberSendingInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'निमन्त्रणाहरू पठाउँदै...',
      one: 'निमन्त्रणा पठाउँदै...',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentToCircle(int count, String circleName) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$circleName मा निमन्त्रणाहरू पठाइयो',
      one: '$circleName मा निमन्त्रणा पठाइयो',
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
          '$circleName सर्कलका लागि अहिलेसम्म $totalString मध्ये $sentString निमन्त्रणा पठाइएको छ। Haven ले बाँकी निमन्त्रणा बढीमा चार दिनसम्म पठाइरहन्छ। यो काम Haven खुला रहेको बेला हुन्छ, र Haven लाई साझेदारी आफैँ फेरि सुरु गर्ने अनुमति छ भने पृष्ठभूमिमा पनि हुन्छ। त्यो अवधि सकिँदा पनि सामेल नहुनुभएको कोही हुनुहुन्छ भने, उहाँलाई हटाएर फेरि थप्नुहोस्।',
      one:
          '$circleName सर्कलका लागि अहिलेसम्म $totalString मध्ये $sentString निमन्त्रणा पठाइएको छ। Haven ले यसलाई बढीमा चार दिनसम्म पठाइरहन्छ। यो काम Haven खुला रहेको बेला हुन्छ, र Haven लाई साझेदारी आफैँ फेरि सुरु गर्ने अनुमति छ भने पृष्ठभूमिमा पनि हुन्छ। त्यो अवधि सकिँदा पनि ती व्यक्ति सामेल हुनुभएको छैन भने, उहाँलाई हटाएर फेरि थप्नुहोस्।',
    );
    return '$_temp0';
  }

  @override
  String addMemberReinviteNeeded(String circleName) {
    return 'Haven ले $circleName सर्कलको निमन्त्रणा पठाउन सक्दैन। ती व्यक्तिलाई हटाएर फेरि थप्नुहोस्।';
  }

  @override
  String get memberCannotReceiveInvitations =>
      'Haven ले तपाईंले छान्नुभएका सबैलाई निमन्त्रणा गर्न सक्दैन, किनभने कम्तीमा एउटा निमन्त्रणा कहाँ पठाउने भनेर यसले पत्ता लगाउन सकेन। तपाईंले छान्नुभएका मानिसहरूलाई आफ्नो एपले निमन्त्रणा प्राप्त गर्न सक्छ कि सक्दैन भनेर जाँच्न भन्नुहोस्, त्यसपछि फेरि प्रयास गर्नुहोस्।';

  @override
  String get addMemberCircleFull =>
      'यो सर्कलमा यस व्यक्तिका लागि ठाउँ छैन, त्यसैले कसैलाई पनि थपिएन।';

  @override
  String get addMemberCircleFullSeveral =>
      'यो सर्कलमा तपाईंले छान्नुभएका सबैका लागि ठाउँ छैन, त्यसैले कसैलाई पनि थपिएन। यसभन्दा कम व्यक्ति भने अटाउन सक्छन्।';

  @override
  String get missedInvitationsShowWho => 'व्यक्तिहरू हेर्नुहोस्';

  @override
  String missedInvitationsTitle(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'निमन्त्रणाहरू पठाउन सकिएन',
      one: 'निमन्त्रणा पठाउन सकिएन',
    );
    return '$_temp0';
  }

  @override
  String get addMemberError => 'सदस्य थप्न सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get qrScannerTitle => 'QR कोड स्क्यान गर्नुहोस्';

  @override
  String get qrScannerToggleFlash => 'फ्ल्यास टगल गर्नुहोस्';

  @override
  String get qrScannerSwitchCamera => 'क्यामेरा बदल्नुहोस्';

  @override
  String get qrScannerInstruction => 'QR कोडलाई फ्रेमभित्र राख्नुहोस्';

  @override
  String get qrScannerScanning => 'स्क्यान गर्दै...';

  @override
  String get qrScannerCameraDenied =>
      'QR कोड स्क्यान गर्न Haven लाई क्यामेरा प्रयोग गर्ने अनुमति चाहिन्छ। तपाईं यसलाई सेटिङमा गएर अनुमति दिन सक्नुहुन्छ।';

  @override
  String get qrScannerCameraUnavailable => 'क्यामेरा अहिले उपलब्ध छैन।';

  @override
  String get circleMemberNoRecentLocation => 'हालसालैको कुनै स्थान छैन';

  @override
  String get circleMemberRemoveTooltip => 'सर्कलबाट हटाउनुहोस्';

  @override
  String circleMemberRemoveDialogTitle(String name) {
    return '$name लाई हटाउने?';
  }

  @override
  String get circleMemberRemoveDialogBody =>
      'बाँकी सर्कल यो परिवर्तनसम्म आइपुगेपछि तिनले यो सर्कलको नयाँ कुनै पनि कुरा पढ्न सक्दैनन्; प्रायः यो केही मिनेटभित्रै हुन्छ, र त्यति बेला अफलाइन रहेको कसैका लागि यसमा बढी समय लाग्छ। तिनले पहिले नै पाइसकेको कुरा तिनकै फोनमा रहन्छ। यो पूर्ववत् गर्न तिनलाई फेरि निमन्त्रणा पठाउनुपर्छ।';

  @override
  String get circleMemberRemoveConfirm => 'हटाउनुहोस्';

  @override
  String circleMemberRemoveInProgress(String name) {
    return '$name लाई हटाइँदै छ…';
  }

  @override
  String circleMemberRemoveSuccess(String name) {
    return '$name लाई सर्कलबाट हटाइयो';
  }

  @override
  String circleMemberRemoveError(String name) {
    return '$name लाई हटाउन सकिएन। केही परिवर्तन भएन — आफ्नो जडान जाँचेर फेरि प्रयास गर्नुहोस्।';
  }

  @override
  String circleMemberRemoveAwaitingAnnouncement(String name) {
    return 'अझै हटाइँदै छ: $name। रिलेहरूको प्रतीक्षा भइरहेको छ। यो पूरा नभएसम्म यो सर्कलसँग केही पनि साझा गरिँदैन।';
  }

  @override
  String get circleMemberAdmin => 'एडमिन';

  @override
  String get circleMemberHintNoLocation => 'कुनै स्थान उपलब्ध छैन';

  @override
  String get circleMemberHintMember => 'सदस्य';

  @override
  String get circleMemberHintTapToCenter =>
      'तिनको स्थानमा नक्सा केन्द्रित गर्न ट्याप गर्नुहोस्';

  @override
  String get pendingMemberRetryTooltip => 'प्रमाणीकरण पुनः प्रयास गर्नुहोस्';

  @override
  String get pendingMemberRemoveTooltip => 'सूचीबाट हटाउनुहोस्';

  @override
  String get pendingMemberValidating => 'प्रमाणित गर्दै';

  @override
  String get pendingMemberValid => 'वैध';

  @override
  String get pendingMemberWarning => 'चेतावनी';

  @override
  String get pendingMemberCheckingAvailability => 'उपलब्धता जाँच्दै...';

  @override
  String get pendingMemberReadyToInvite => 'निमन्त्रणा गर्न तयार';

  @override
  String get pendingMemberNeedsUpdate =>
      'तिनले Haven अपडेट गर्नुपर्छ वा खोल्नुपर्छ';

  @override
  String get memberKeyPackageStale =>
      'Haven ले अहिले तिनलाई निमन्त्रणा गर्न सक्दैन। तिनलाई Haven खोल्न भन्नुहोस्, त्यसपछि फेरि प्रयास गर्नुहोस्।';

  @override
  String get memberSearchHint => 'सार्वजनिक कुञ्जी लेख्नुहोस्...';

  @override
  String get memberSearchPasteTooltip => 'क्लिपबोर्डबाट टाँस्नुहोस्';

  @override
  String get memberSearchAddTooltip => 'सदस्य थप्नुहोस्';

  @override
  String get memberSearchScanTooltip => 'QR कोड स्क्यान गर्नुहोस्';

  @override
  String get memberSearchHelper =>
      'सम्पर्कहरूसँग तिनको सार्वजनिक कुञ्जी वा QR कोड माग्नुहोस्';

  @override
  String get memberSearchNoValidId => 'कुनै वैध सार्वजनिक कुञ्जी फेला परेन';

  @override
  String get memberSearchAlreadyAdded => 'सदस्य पहिल्यै थपिएको छ';

  @override
  String get memberPickerSectionRoster => 'तपाईंका सर्कलका सदस्यहरू';

  @override
  String get memberPickerTierRoster => 'तपाईंका सर्कलका सदस्य';

  @override
  String get memberPickerNoMatches => 'तपाईंका सर्कलमा मिल्ने कोही फेला परेन';

  @override
  String get memberPickerLoading => 'तपाईंका सर्कलका मानिसहरू लोड गर्दै';

  @override
  String get memberPickerDirectoryUnavailable =>
      'तपाईंका सर्कलका मानिसहरूको सूची अहिलेलाई लोड गर्न सकिएन';

  @override
  String memberPickerMatchesAnnouncement(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'मिल्ने व्यक्ति: $countString';
  }

  @override
  String get memberPickerReasonSelf => 'यो तपाईंको आफ्नै सार्वजनिक कुञ्जी हो';

  @override
  String get memberPickerReadPublicKey => 'सार्वजनिक कुञ्जी पढेर सुनाउनुहोस्';

  @override
  String get memberPickerSectionRecent => 'हालसालै तपाईंका सर्कलमा रहेकाहरू';

  @override
  String get memberPickerTierRecent => 'हालसालै तपाईंका सर्कलमा';

  @override
  String get memberPickerNicknameNote =>
      'तपाईंले राखेको उपनाम, तिनको सार्वजनिक नाम होइन';

  @override
  String memberPickerCollisionCircleLabel(String circleName) {
    return 'सर्कल: $circleName';
  }

  @override
  String get memberPickerStrangerLookingUp => 'प्रकाशित प्रोफाइल खोज्दै…';

  @override
  String get memberPickerStrangerNotFound => 'कुनै प्रकाशित नाम फेला परेन';

  @override
  String memberPickerStrangerFoundAnnouncement(String name) {
    return 'प्रकाशित नाम: $name';
  }

  @override
  String selectedMembersMore(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '+$countString थप';
  }

  @override
  String get invitationCardHeading => 'कुनै सर्कलको निमन्त्रणा';

  @override
  String invitationCardSemantics(String inviter) {
    return 'एउटा सर्कलमा सामेल हुने निमन्त्रणा, $inviter बाट आएको हो';
  }

  @override
  String invitationCardInvitedBySemantics(String inviter) {
    return 'सार्वजनिक कुञ्जी $inviter बाट आएको निमन्त्रणा';
  }

  @override
  String invitationCardInvitedBy(String inviter) {
    return 'निमन्त्रणा गर्ने: $inviter';
  }

  @override
  String get invitationCardNicknameNote =>
      'तपाईंले राखेको उपनाम, तिनको सार्वजनिक नाम होइन';

  @override
  String get invitationCardJustNow => 'भर्खरै';

  @override
  String invitationCardDaysAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}d अघि';
  }

  @override
  String invitationCardHoursAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}h अघि';
  }

  @override
  String invitationCardMinutesAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '${countString}m अघि';
  }

  @override
  String get invitationCardDecline => 'अस्वीकार गर्नुहोस्';

  @override
  String get invitationCardAccept => 'स्वीकार गर्नुहोस्';

  @override
  String get invitationAcceptedSnack => 'निमन्त्रणा स्वीकार गरियो';

  @override
  String get invitationDeclinedSnack => 'निमन्त्रणा अस्वीकार गरियो';

  @override
  String get invitationAcceptError =>
      'निमन्त्रणा स्वीकार गर्न सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String invitationNeedsNewInviteError(String name) {
    return 'यो निमन्त्रणा अब प्रयोग गर्न सकिँदैन। तपाईंलाई फेरि निमन्त्रणा गर्न $name लाई भन्नुहोस्। तिनले पहिले Haven अपडेट गर्नुपर्ने हुन सक्छ।';
  }

  @override
  String get rejoinDialogTitle => 'यो सर्कलमा फेरि सामेल हुने?';

  @override
  String rejoinDialogBody(String inviterName, String circleName) {
    return 'निमन्त्रणा गर्ने: $inviterName। तपाईंलाई “$circleName” सर्कलमा निमन्त्रणा गरिएको छ, जुन यस फोनमा पहिल्यै छ। तपाईंलाई यसबाट हटाइएको थियो र फेरि निमन्त्रणा गरिएको छ भने यस्तो हुन सक्छ। फेरि सामेल हुँदा यस फोनमा भएको सर्कलको प्रति बदलिन्छ। “अस्वीकार गर्नुहोस्” थिच्दा यो निमन्त्रणा सधैँका लागि अन्त्य हुन्छ; “रद्द गर्नुहोस्” थिच्दा यो पछिका लागि रहन्छ।';
  }

  @override
  String rejoinDialogBodyUnnamed(String circleName) {
    return 'तपाईंलाई “$circleName” सर्कलमा निमन्त्रणा गरिएको छ, जुन यस फोनमा पहिल्यै छ। तपाईंलाई यसबाट हटाइएको थियो र फेरि निमन्त्रणा गरिएको छ भने यस्तो हुन सक्छ। फेरि सामेल हुँदा यस फोनमा भएको सर्कलको प्रति बदलिन्छ। “अस्वीकार गर्नुहोस्” थिच्दा यो निमन्त्रणा सधैँका लागि अन्त्य हुन्छ; “रद्द गर्नुहोस्” थिच्दा यो पछिका लागि रहन्छ।';
  }

  @override
  String get rejoinDialogConfirm => 'फेरि सामेल हुनुहोस्';

  @override
  String invitationRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'तपाईं एकै समयमा $limitString सर्कलमा मात्र रहन सक्नुहुन्छ। यो निमन्त्रणा बाँकी रहन्छ: कुनै एक सर्कल छोड्नुहोस्, त्यसपछि यसलाई स्वीकार गर्नुहोस्।';
  }

  @override
  String get invitationOwnChangeUnresolvedError =>
      'यो निमन्त्रणा अहिले स्वीकार गर्न सकिँदैन। यो फोनले सर्कलमा गरेको एउटा परिवर्तन अझै कुनै रिलेले पुष्टि गर्ने प्रतीक्षामा छ। तपाईंको निमन्त्रणा कायमै छ। तपाईं यसलाई पछि स्वीकार गर्न सक्नुहुन्छ।';

  @override
  String get invitationDeclineError =>
      'निमन्त्रणा अस्वीकार गर्न सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get circleSelectorLabel => 'सर्कल चयनकर्ता';

  @override
  String get circleSelectorPlaceholder => 'एउटा सर्कल चयन गर्नुहोस्';

  @override
  String get circleSelectorNewCircle => 'नयाँ सर्कल';

  @override
  String get circleSelectorLoadError => 'सर्कलहरू लोड गर्न सकिएन';

  @override
  String get circleSelectorStillLoading => 'अझै लोड हुँदै छ…';

  @override
  String get circleSelectorExpandedAnnouncement => 'सर्कल सूची विस्तार गरियो';

  @override
  String get circleSelectorCollapsedAnnouncement =>
      'सर्कल सूची संक्षिप्त गरियो';

  @override
  String get circleDetailsButtonTooltip => 'सर्कल विवरण';

  @override
  String get circleDetailsTitle => 'सर्कल विवरण';

  @override
  String circleDetailsMembersWithEpoch(String members, int epoch) {
    final intl.NumberFormat epochNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String epochString = epochNumberFormat.format(epoch);

    return '$members · एपोक $epochString';
  }

  @override
  String circleDetailsMetaWithExpiry(String meta, String expiry) {
    return '$meta · समयसीमा $expiry';
  }

  @override
  String circleDetailsExpiryMinutesShort(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString मिनेट',
      one: '$countString मिनेट',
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
      other: '$countString सेकेन्ड',
      one: '$countString सेकेन्ड',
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
      other: 'करिब $countString मिनेट',
      one: 'करिब $countString मिनेट',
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
      other: '$countString सेकेन्ड',
      one: '$countString सेकेन्ड',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySemantics(String meta, String expiry) {
    return '$meta। Haven ले रिलेहरूलाई तपाईंले यो सर्कलमा पठाउने स्थान अपडेटहरू $expiry पछि हटाउन अनुरोध गर्छ।';
  }

  @override
  String get circleDetailsRelaysHeading => 'यस सर्कलका रिलेहरू';

  @override
  String get circleDetailsNoRelays => '(कुनै अभिलेख छैन)';

  @override
  String get circleDetailsRelaysNote =>
      'यस सर्कलका इन्क्रिप्टेड अपडेट यिनै रिलेहरूमार्फत जान्छन्। यी रिले सर्कल बन्दा नै तोकिएका थिए, र यिनलाई Haven मा अहिलेसम्म बदल्न मिल्दैन। तपाईंको रिले सूचीमा गरिने सम्पादनले यिनलाई असर गर्दैन।';

  @override
  String get circleDetailsAddMember => 'सदस्य थप्नुहोस्';

  @override
  String get circleDetailsLeaveCircle => 'सर्कल छोड्नुहोस्';

  @override
  String get circleDetailsLeavingInProgress => 'सर्कल छोड्दै…';

  @override
  String get leaveCircleDialogTitle => 'सर्कल छोड्नुहोस्';

  @override
  String get leaveCircleDialogBody =>
      'यो सर्कल छोड्ने? तपाईंले यसका सदस्यलाई आफ्नो स्थान पठाउन बन्द गर्नुहुनेछ र तिनको स्थान पनि देख्न पाउनुहुनेछैन। तपाईंले पठाएको अन्तिम स्थान तिनका फोनमा एक दिनसम्म रहन्छ। यो पूर्ववत् गर्न सकिँदैन: फेरि सामेल हुन तपाईंलाई नयाँ निमन्त्रणा चाहिन्छ।';

  @override
  String get leaveDisbandedCircleDialogBody =>
      'यो सर्कल समाप्त भएको छ, त्यसैले यससँग अब केही पनि साझा गरिँदैन। सर्कल छोड्दा यो यस फोनबाट हट्छ।';

  @override
  String get leaveRemovedCircleDialogBody =>
      'तपाईं अब यो सर्कलमा हुनुहुन्न, त्यसैले यससँग केही पनि साझा गरिँदैन। सर्कल छोड्दा यो यस फोनबाट हट्छ।';

  @override
  String get leaveCircleDialogAdminNote =>
      'तपाईं यो सर्कलको एडमिन हुनुहुन्छ। तपाईंले छोड्नुअघि, सर्कल चलिरहोस् भनेर Haven ले अर्को कुनै सदस्यलाई एडमिन बनाउने प्रयास गर्छ।';

  @override
  String get leaveCircleConfirm => 'छोड्नुहोस्';

  @override
  String get leaveCircleIdentityUnavailable => 'परिचय उपलब्ध छैन';

  @override
  String get leaveCircleSuccess => 'सर्कल सफलतापूर्वक छोडियो';

  @override
  String get leaveCircleError => 'सर्कल छोड्न सकिएन';

  @override
  String get legacyCircleRecreateCta => 'सर्कल फेरि बनाउनुहोस्';

  @override
  String get storageResetTitle => 'Haven अपडेट भएको छ';

  @override
  String get storageResetKept =>
      'तपाईंको परिचय परिवर्तन भएको छैन, र तपाईंले पहिल्यै प्रकाशित गरेको सार्वजनिक प्रोफाइल जस्ताको तस्तै रहन्छ।';

  @override
  String get storageResetLost =>
      'Haven को नयाँ इन्क्रिप्शन इन्जिनमा सर्न यो अपडेटअघि बनाइएका सर्कलहरू हटाइए। तिनलाई फेरि बनाउनुहोस् र तिनका सदस्यहरूलाई फेरि निमन्त्रणा दिनुहोस्। यो अपडेटअघि तपाईंले मानिसहरूलाई दिएका उपनामहरू र त्यतिबेलासम्म सुरक्षित गर्ने काम पूरा नभएका प्रोफाइल परिवर्तनहरू पनि हटाइए।';

  @override
  String get storageResetRelays =>
      'यो अपडेटले तपाईंका रिले सेटिङहरू Haven का पूर्वनिर्धारित सेटिङहरूमा रिसेट गर्‍यो। तपाईंले जारी नराखेसम्म वा रिले सेटिङहरूबाट नफर्केसम्म यी सेटिङहरू प्रकाशित हुँदैनन्, त्यसैले तपाईं पहिले आफ्ना रिलेहरू थप्न सक्नुहुन्छ।';

  @override
  String get storageResetContinue => 'जारी राख्नुहोस्';

  @override
  String get storageResetOpenRelaySettings => 'रिले सेटिङहरू';

  @override
  String get storageResetAcknowledgeFailed =>
      'Haven ले तपाईंको जवाफ सुरक्षित गर्न सकेन। यो सुरक्षित नभएसम्म Haven ले तपाईंका रिले सेटिङहरू वा निमन्त्रणा कुञ्जी प्रकाशित गर्दैन, त्यसैले अहिले कसैले पनि तपाईंलाई निमन्त्रणा गर्न सक्दैन। फेरि प्रयास गर्नुहोस्, नत्र अर्को पटक Haven खुल्दा फेरि सोधिनेछ।';

  @override
  String get circlesPanelCollapsedAnnouncement =>
      'सर्कल प्यानल संक्षिप्त गरियो';

  @override
  String get circlesPanelExpandedAnnouncement => 'सर्कल प्यानल विस्तार गरियो';

  @override
  String get circlesPanelSlightlyOpenAnnouncement => 'सर्कल प्यानल अलिकति खुला';

  @override
  String get circlesPanelHalfOpenAnnouncement => 'सर्कल प्यानल आधा खुला';

  @override
  String get circleMemberAnnouncementSelf => 'तपाईं';

  @override
  String get circleMemberAnnouncementFallback => 'सदस्य';

  @override
  String get invitationsRefreshTooltip => 'निमन्त्रणाहरू ताजा गर्नुहोस्';

  @override
  String get invitationsLoadError => 'निमन्त्रणाहरू लोड गर्न सकिएन';

  @override
  String invitationsNoticeRefused(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '$countString इनबक्स रिलेले Haven लाई तपाईंका निमन्त्रणाहरू पढ्न दिएनन्, त्यसैले ती रिलेमा मात्र पठाइएको निमन्त्रणा तपाईंकहाँ पुग्दैन। रिले सेटिङहरूमा गएर तिनलाई हटाउनुहोस् वा अर्को रिले थप्नुहोस्।',
      one:
          'एउटा इनबक्स रिलेले Haven लाई तपाईंका निमन्त्रणाहरू पढ्न दिएन, त्यसैले त्यहाँ मात्र पठाइएको निमन्त्रणा तपाईंकहाँ पुग्दैन। रिले सेटिङहरूमा गएर त्यसलाई हटाउनुहोस् वा अर्को रिले थप्नुहोस्।',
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
          '$countString निमन्त्रणा आइपुगे, तर तिनलाई यो यन्त्रमा सुरक्षित गर्न सकिएन।',
      one:
          'एउटा निमन्त्रणा आइपुग्यो, तर यसलाई यो यन्त्रमा सुरक्षित गर्न सकिएन।',
    );
    return '$_temp0';
  }

  @override
  String get invitationsNoticeOffline =>
      'Haven ले तपाईंका इनबक्स रिलेहरूसम्म पुग्न सकेन, त्यसैले नयाँ निमन्त्रणाहरू अझै देखिन सक्दैनन्।';

  @override
  String get invitationsNoticeIncomplete =>
      'Haven ले तपाईंका सबै इनबक्स रिलेहरू जाँच्ने काम पूरा गर्न सकेन, त्यसैले केही निमन्त्रणाहरू अझै नदेखिन सक्छन्।';

  @override
  String get invitationsNoticeOpenRelaySettings => 'रिले सेटिङहरू';

  @override
  String get invitationsEmptyTitle => 'कुनै निमन्त्रणा छैन';

  @override
  String get invitationsEmptyMessage =>
      'कसैले तपाईंलाई सर्कलमा निमन्त्रणा गर्दा, यो यहाँ देखिनेछ।';

  @override
  String get refreshRingSemanticNoInbox =>
      'कुनै इनबक्स कन्फिगर गरिएको छैन, रिले सेटिङहरू खोल्छ';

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
      other: '$totalString मध्ये $checkedString रिले जाँचिए',
      one: '1 मध्ये $checkedString रिले जाँचियो',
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
      other: 'सबै $totalString रिलेमा निमन्त्रणाहरू जाँचिए',
      one: 'रिलेमा निमन्त्रणाहरू जाँचिए',
    );
    return '$_temp0';
  }

  @override
  String get refreshRingSemanticInboxNone =>
      'कुनै पनि रिलेमा निमन्त्रणाहरू जाँच्न सकिएन';

  @override
  String refreshRingSemanticInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return '$totalString मध्ये $okString रिलेमा निमन्त्रणाहरू जाँचिए';
  }

  @override
  String get refreshRingAnnouncementChecking => 'रिलेहरू जाँच्दै';

  @override
  String get refreshRingAnnouncementInboxAll =>
      'हरेक रिलेमा निमन्त्रणाहरू जाँचिए';

  @override
  String refreshRingAnnouncementInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return '$totalString मध्ये $okString रिलेमा निमन्त्रणाहरू जाँचिए';
  }

  @override
  String get refreshRingAnnouncementInboxNone =>
      'कुनै पनि रिलेमा निमन्त्रणाहरू जाँच्न सकिएन';

  @override
  String get refreshRingAnnouncementNoInbox => 'कुनै इनबक्स कन्फिगर गरिएको छैन';

  @override
  String get identityTitle => 'परिचय';

  @override
  String get identityLoadError =>
      'तपाईंको परिचय लोड गर्दा केही गडबड भयो। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get identityMissingTitle => 'परिचय छैन';

  @override
  String get identityMissingMessage =>
      'तपाईंको परिचय हरायो। Haven प्रयोग गरिरहन नयाँ परिचय सेटअप गर्नुहोस्।';

  @override
  String get identitySetUpCta => 'परिचय सेटअप गर्नुहोस्';

  @override
  String get identityUnreadableTitle => 'परिचय अझै उपलब्ध छैन';

  @override
  String get identityUnreadableMessage =>
      'Haven ले अहिले यस फोनमा तपाईंको परिचय पढ्न सक्दैन। यसको अर्थ परिचय हराएको हो भन्ने होइन: Haven ले प्रयास गरिरहन्छ, र पढ्न सकिनेबित्तिकै यसलाई यहाँ देखाउँछ।';

  @override
  String get identityPublicKeyQrTitle => 'सार्वजनिक कुञ्जी QR';

  @override
  String get identityPublicKeyQrSubtitle =>
      'अरूले तपाईंलाई सर्कलमा कसरी निमन्त्रणा गर्छन्';

  @override
  String get identityAdvancedTitle => 'उन्नत';

  @override
  String get identityAdvancedSubtitle =>
      'सार्वजनिक कुञ्जी, गोप्य कुञ्जी, मेटाउने';

  @override
  String get profileIsPublicNoticeTitle => 'प्रोफाइल सार्वजनिक छ';

  @override
  String get profileIsPublicNoticeBody =>
      'तपाईंको प्रदर्शन नाम र फोटो Nostr सञ्जालमा जो कसैलाई पनि देखिन्छन्, तपाईंका सर्कलका सदस्यलाई मात्र होइन। सार्वजनिक बनाउन तपाईं सहज हुनुहुने कुरा मात्र साझा गर्नुहोस्।';

  @override
  String get identityAdvancedExportError =>
      'गोप्य कुञ्जी निर्यात गर्न सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get identityAdvancedDeleteTitle => 'परिचय मेटाउने?';

  @override
  String get identityAdvancedDeleteBody =>
      'यसले यो फोनबाट तपाईंको परिचय र सर्कलका सबै डाटा मेटाउँछ। त्यसअन्तर्गत पहिले नै प्रकाशित भइसकेको कुरा जहाँ छ त्यहीँ रहिरहन्छ: तपाईंको नाम र कुञ्जीहरू ती बोक्ने रिलेहरूमा, र तपाईंको फोटो अपलोड भएको जुनसुकै तस्बिर सर्भरमा। पछि यही परिचय पुनर्प्राप्त गर्न चाहनुहुन्छ भने गोप्य कुञ्जी ब्याकअप गरेको सुनिश्चित गर्नुहोस्।';

  @override
  String get identityAdvancedDeleteConfirm => 'मेटाउनुहोस्';

  @override
  String get identityAdvancedDeletedSnack => 'परिचय मेटाइयो';

  @override
  String get identityAdvancedDeleteError =>
      'परिचय मेटाउन सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get identityAdvancedDeletingProgress => 'तपाईंको परिचय मेटाइँदै छ…';

  @override
  String identityAdvancedCopiedToClipboard(String label) {
    return '$label क्लिपबोर्डमा प्रतिलिपि गरियो';
  }

  @override
  String get identityAdvancedSecretCopiedWarning =>
      'गोप्य कुञ्जी प्रतिलिपि गरियो। चेतावनी: अन्य एपले तपाईंको क्लिपबोर्ड पढ्न सक्छन्। यसलाई कतै सुरक्षित ठाउँमा टाँस्नुहोस् र आफ्नो क्लिपबोर्ड खाली गर्नुहोस्।';

  @override
  String get identityAdvancedMissingBody => 'कुनै परिचय सेटअप गरिएको छैन।';

  @override
  String get identityAdvancedPublicKeyLabel => 'सार्वजनिक कुञ्जी';

  @override
  String get identityAdvancedPublicKeyHexLabel => 'सार्वजनिक कुञ्जी (hex)';

  @override
  String get identityAdvancedCopyValue => 'सार्वजनिक कुञ्जी';

  @override
  String get identityAdvancedCopyPublicKeyTooltip =>
      'सार्वजनिक कुञ्जी प्रतिलिपि गर्नुहोस्';

  @override
  String get identityAdvancedCopyHexTooltip => 'hex प्रतिलिपि गर्नुहोस्';

  @override
  String get identityAdvancedSecretKeyTitle => 'गोप्य कुञ्जी';

  @override
  String get identityAdvancedSecretKeyWarning =>
      'तपाईंको गोप्य कुञ्जीले तपाईंको परिचयमा पूर्ण पहुँच दिन्छ। यसलाई कहिल्यै कसैसँग साझा नगर्नुहोस्।';

  @override
  String get identityAdvancedRevealSecretKey => 'गोप्य कुञ्जी देखाउनुहोस्';

  @override
  String get identityAdvancedHideSecretKey => 'गोप्य कुञ्जी लुकाउनुहोस्';

  @override
  String get identityAdvancedCopySecretKeyTooltip =>
      'गोप्य कुञ्जी प्रतिलिपि गर्नुहोस्';

  @override
  String get identityAdvancedDeleteIdentityCta => 'परिचय मेटाउनुहोस्';

  @override
  String get qrCodeLoadError =>
      'तपाईंको सार्वजनिक कुञ्जी लोड गर्दा केही गडबड भयो। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get qrCodeYourPublicKeyLabel => 'तपाईंको सार्वजनिक कुञ्जी';

  @override
  String get qrCodeWhatIsThisTitle => 'यो के हो?';

  @override
  String get qrCodeExplainerKeys =>
      'Haven Nostr मा चल्छ, जुन कुनै कम्पनी खाता वा साइन-अप नभएको खुला सञ्जाल हो। तपाईंको परिचय भनेको कुञ्जीहरूको एक जोडा मात्र हो: तपाईंले मात्र राख्ने गोप्य कुञ्जी, र त्यसैबाट बनेको यो सार्वजनिक कुञ्जी।';

  @override
  String get qrCodeExplainerUsername =>
      'तपाईंको सार्वजनिक कुञ्जी साझा गर्न सुरक्षित प्रयोगकर्ता नाम जस्तै काम गर्छ। मानिसहरूले तपाईंलाई सर्कलमा निमन्त्रणा गर्न यो कोड स्क्यान गर्छन्, वा तपाईंको सार्वजनिक कुञ्जी टाँस्छन्। यो साझा गर्दा तपाईं कहाँ हुनुहुन्छ भन्ने खुल्न सक्दैन। तपाईंको प्रदर्शन नाम र फोटो पहिले नै सार्वजनिक छन्, त्यसैले यसले थप केही जोड्दैन।';

  @override
  String get displayNameCardTitle => 'प्रदर्शन नाम';

  @override
  String get displayNameCardLoadError =>
      'तपाईंको प्रदर्शन नाम लोड गर्न सकिएन। पछि फेरि प्रयास गर्नुहोस्।';

  @override
  String get displayNameCardHint => 'आफ्नो प्रदर्शन नाम लेख्नुहोस्';

  @override
  String get displayNameCardSavedLabel => 'प्रदर्शन नाम सुरक्षित गरियो';

  @override
  String get displayNameCardSaveLabel => 'प्रदर्शन नाम सुरक्षित गर्नुहोस्';

  @override
  String get displayNameCardSavingLabel => 'प्रदर्शन नाम सुरक्षित गर्दै';

  @override
  String get displayNameCardRetryLabel =>
      'सुरक्षित गर्न सकिएन। पुनः प्रयास गर्नुहोस्';

  @override
  String get displayNameCardSavedAnnouncement => 'प्रदर्शन नाम सुरक्षित गरियो';

  @override
  String get displayNameCardSaveFailedAnnouncement =>
      'सुरक्षित गर्न सकिएन, फेरि प्रयास गर्नुहोस्';

  @override
  String get npubQrCopiedSnack =>
      'सार्वजनिक कुञ्जी क्लिपबोर्डमा प्रतिलिपि गरियो';

  @override
  String get npubQrCopyButton => 'सार्वजनिक कुञ्जी प्रतिलिपि गर्नुहोस्';

  @override
  String get circleMemberPublicKeyCopied =>
      'सार्वजनिक कुञ्जी क्लिपबोर्डमा प्रतिलिपि गरियो';

  @override
  String get circleMemberCopyPublicKeyHint =>
      'सार्वजनिक कुञ्जी प्रतिलिपि गर्नुहोस्';

  @override
  String get circleMemberSetNicknameMenuItem => 'उपनाम सेट गर्नुहोस्';

  @override
  String get circleMemberCopyPublicKeyMenuItem =>
      'सार्वजनिक कुञ्जी प्रतिलिपि गर्नुहोस्';

  @override
  String get memberProfileRefreshErrorGeneric =>
      'प्रोफाइलहरू ताजा गर्न सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get memberDetailSheetTitle => 'सदस्य विवरण';

  @override
  String get memberNicknameSheetHint => 'उपनाम लेख्नुहोस्';

  @override
  String get memberNicknameSheetLabel => 'उपनाम';

  @override
  String get memberNicknameSheetSave => 'उपनाम सुरक्षित गर्नुहोस्';

  @override
  String get memberNicknameSheetClear => 'उपनाम हटाउनुहोस्';

  @override
  String get memberNicknameSheetSavedAnnouncement => 'उपनाम सुरक्षित गरियो';

  @override
  String get memberNicknameSheetClearedAnnouncement => 'उपनाम हटाइयो';

  @override
  String get memberNicknameSheetSavedLabel => 'उपनाम सुरक्षित गरियो';

  @override
  String get memberNicknameSheetNoneLabel => 'कुनै उपनाम राखिएको छैन';

  @override
  String get memberNicknameSheetSavingLabel => 'उपनाम सुरक्षित गर्दै';

  @override
  String get memberNicknameSheetRetryLabel =>
      'उपनाम सुरक्षित गर्न सकिएन। पुनः प्रयास गर्नुहोस्';

  @override
  String get memberNicknameSheetSaveFailedAnnouncement =>
      'उपनाम सुरक्षित गर्न सकिएन, फेरि प्रयास गर्नुहोस्';

  @override
  String get npubQrScanLabel => 'मलाई थप्न स्क्यान गर्नुहोस्';

  @override
  String get npubQrSemanticsLabel => 'तपाईंको सार्वजनिक कुञ्जीको QR कोड';

  @override
  String get photoHeaderRemoveTitle => 'प्रोफाइल फोटो हटाउने?';

  @override
  String get photoHeaderRemoveBody =>
      'यसले तपाईंको सार्वजनिक प्रोफाइलबाट तपाईंको फोटो हटाउँछ। तस्बिर फाइल अपलोड भएको जुनसुकै सर्भरमा रहिरहन्छ, र अरूले पहिले नै डाउनलोड गरिसकेका प्रतिहरू तिनीहरूसँगै रहन्छन्।';

  @override
  String get photoHeaderEditPhoto => 'फोटो सम्पादन गर्नुहोस्';

  @override
  String get photoHeaderRemove => 'हटाउनुहोस्';

  @override
  String get photoHeaderViewPhotoSemantics => 'प्रोफाइल फोटो हेर्नुहोस्';

  @override
  String get photoHeaderAddPhotoSemantics => 'प्रोफाइल फोटो थप्नुहोस्';

  @override
  String get photoHeaderChangePhotoSemantics => 'प्रोफाइल फोटो बदल्नुहोस्';

  @override
  String get avatarPickerPhotoUpdatedAnnouncement => 'फोटो अपडेट गरियो।';

  @override
  String get avatarPickerPhotoRemoved => 'फोटो हटाइयो।';

  @override
  String get avatarPickerRemoveError =>
      'तपाईंको फोटो हटाउन सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get avatarPickerUpdateError =>
      'तपाईंको फोटो अपडेट गर्न सकिएन। कृपया फेरि प्रयास गर्नुहोस्।';

  @override
  String get avatarPickerCropTitle => 'फोटो क्रप गर्नुहोस्';

  @override
  String get avatarPickerCropDone => 'भयो';

  @override
  String get avatarPickerCropCancel => 'रद्द गर्नुहोस्';

  @override
  String get avatarFullscreenClose => 'बन्द गर्नुहोस्';

  @override
  String get avatarFullscreenSemantics => 'प्रोफाइल फोटो, पूर्ण स्क्रिन';

  @override
  String get avatarFullscreenLoadError => 'फोटो लोड गर्न सकिएन';

  @override
  String get mapLocationOffMessage =>
      'नक्सामा आफूलाई र आफ्ना सर्कलहरूलाई देख्न स्थान सक्रिय गर्नुहोस्।';

  @override
  String get mapGettingLocation => 'स्थान प्राप्त गर्दै...';

  @override
  String get mapLocationOffTitle => 'स्थान निष्क्रिय छ';

  @override
  String get mapLocationErrorTitle => 'स्थान त्रुटि';

  @override
  String get mapLocationUnavailable => 'स्थान अस्थायी रूपमा उपलब्ध छैन';

  @override
  String get mapLocationNoPermissionTitle =>
      'Haven ले तपाईंको स्थान प्रयोग गर्न सक्दैन';

  @override
  String get mapLocationSharingStoppedServiceOff =>
      'यो यन्त्रमा स्थान निष्क्रिय भएकाले Haven ले तपाईंको स्थान तपाईंका सर्कलसँग साझा गर्न छाडेको छ। फेरि सुरु गर्न स्थान सक्रिय गर्नुहोस्।';

  @override
  String get mapLocationSharingStoppedPermission =>
      'Haven लाई अब तपाईंको स्थान प्रयोग गर्ने अनुमति छैन, त्यसैले साझेदारी रोकिएको छ। फेरि सुरु गर्न Haven का लागि स्थानलाई अनुमति दिनुहोस्।';

  @override
  String get mapLocationSharingStoppedPermissionSettings =>
      'सिस्टम सेटिङमा Haven का लागि स्थानको पहुँच बन्द गरिएको छ, त्यसैले साझेदारी रोकिएको छ। फेरि सुरु गर्न त्यहीँ गएर अनुमति दिनुहोस्।';

  @override
  String get mapLocationSharingStoppedBoth =>
      'Haven ले तपाईंको स्थान साझा गर्न छाडेको छ। यो यन्त्रमा स्थान सक्रिय गर्नुहोस् र Haven लाई स्थान प्रयोग गर्ने अनुमति दिनुहोस्।';

  @override
  String get mapLocationSharingStoppedUnknown =>
      'Haven ले तपाईंको स्थान पाउन छाडेको छ, त्यसैले साझेदारी रोकिएको छ। स्थान सक्रिय छ र Haven लाई त्यो प्रयोग गर्ने अनुमति छ कि छैन जाँच्नुहोस्।';

  @override
  String get mapLocationAccessRestoredAnnouncement =>
      'Haven ले अब तपाईंको स्थान प्रयोग गर्न सक्छ। साझेदारी फेरि सुरु भएको छ।';

  @override
  String get clockSkewTitle => 'यो फोनको घडी मिलेको छैन';

  @override
  String get clockSkewBodyRejected =>
      'Haven ले पठाउने कुरामा यो फोनले राख्ने समय रिलेहरूले अस्वीकार गर्छन्। त्यसैले तपाईंको स्थान तपाईंका सर्कलहरूसम्म नपुग्न सक्छ, र अरूले तपाईंलाई निमन्त्रणा गर्न नसक्न पनि सक्छन्। यो मिलाउन सिस्टम सेटिङमा मिति र समय स्वतः सेट गर्ने सुविधा सक्रिय गर्नुहोस्।';

  @override
  String get clockSkewBodyBehind =>
      'यो फोनको समय तपाईंका सर्कलका अरू सदस्यहरूको भन्दा पछाडि छ। यसले तपाईंको स्थान पठाउँछ त, तर त्यसको समयसीमा चाँडै सकिन्छ, त्यसैले तपाईंका सर्कलहरूले केही वा सबै स्थान नदेख्न सक्छन्। यो मिलाउन सिस्टम सेटिङमा मिति र समय स्वतः सेट गर्ने सुविधा सक्रिय गर्नुहोस्।';

  @override
  String get clockSkewResolvedAnnouncement => 'घडीको समस्या हटेको छ।';

  @override
  String get clockSkewTitleDisagreement =>
      'तपाईंका कुनै एक सर्कलमा एउटा घडी मिलेको छैन';

  @override
  String get clockSkewBodyDisagreement =>
      'यो फोनको घडी र अर्को एक जना सदस्यको घडीबीच दुई मिनेट वा त्यसभन्दा बढी फरक छ। यदि नमिलेको घडी यो फोनकै हो भने, यसले पठाउने स्थानहरूको समयसीमा कसैले देख्नुअघि नै सकिन सक्छ। यो फोनको घडी चाहिँ मिलेको छ भन्ने सुनिश्चित गर्न सिस्टम सेटिङमा मिति र समय स्वतः सेट गर्ने सुविधा सक्रिय गर्नुहोस्।';

  @override
  String get clockSkewDisagreementResolvedAnnouncement =>
      'घडीको चेतावनी हटेको छ।';

  @override
  String get sharingHealthTitleStopped => 'स्थान साझेदारी रोकिएको छ';

  @override
  String get sharingHealthTitleNotSending => 'तपाईंको स्थान साझा भइरहेको छैन';

  @override
  String get sharingHealthTitleNotReceiving =>
      'अरू सदस्यका स्थान तपाईंसम्म आइरहेका छैनन्';

  @override
  String sharingHealthNoUpdatesMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'करिब $countString मिनेटदेखि कुनै अपडेट छैन',
      one: 'करिब १ मिनेटदेखि कुनै अपडेट छैन',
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
      other: 'करिब $countString घण्टादेखि कुनै अपडेट छैन',
      one: 'करिब १ घण्टादेखि कुनै अपडेट छैन',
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
      other: 'करिब $countString दिनदेखि कुनै अपडेट छैन',
      one: 'करिब १ दिनदेखि कुनै अपडेट छैन',
    );
    return '$_temp0';
  }

  @override
  String get sharingHealthRepairAction => 'मिलाउनुहोस्';

  @override
  String get sharingHealthRepairScheduled =>
      'यो सर्कलका अरू कुनै परिवर्तन नआइरहेको बेला Haven ले यो सर्कल मिलाउनेछ। अरूका फोनले त्यो मिलाउने परिवर्तन पाएपछि, ती फोनमा पनि यो सर्कल अद्यावधिक हुनेछ।';

  @override
  String get sharingHealthRepairNothingToDo =>
      'अहिले मिलाउनुपर्ने केही छैन। Haven ले प्रयास गरिरहनेछ।';

  @override
  String get sharingHealthRepairUnresolvedAnnouncement =>
      'स्थान साझेदारी अझै चलेको छैन।';

  @override
  String get sharingHealthResumedAnnouncement =>
      'स्थान साझेदारी फेरि चल्न थालेको छ।';

  @override
  String get sharingHealthTitleQuarantined =>
      'Haven ले अहिले यो सर्कल खोल्न सक्दैन';

  @override
  String get sharingHealthBodyQuarantined =>
      'यो फोनमा यो सर्कल लोड गर्दा केही गडबड भयो। सर्कल अझै यहीँ छ।';

  @override
  String get sharingHealthTitleDisbanded => 'यो सर्कल समाप्त भएको छ';

  @override
  String get sharingHealthBodyDisbanded =>
      'एक जना एडमिनले यो सर्कल समाप्त गर्नुभयो, त्यसैले यससँग अब केही पनि साझा गरिँदैन। यस फोनबाट हटाउन यसलाई छोड्नुहोस्।';

  @override
  String get sharingHealthTitleRemoved => 'तपाईं अब यो सर्कलमा हुनुहुन्न';

  @override
  String get sharingHealthBodyRemoved =>
      'यो सर्कलसँग अब केही पनि साझा गरिँदैन। तपाईंलाई फेरि निमन्त्रणा गरियो भने, त्यो निमन्त्रणा स्वीकार गर्दा यो सर्कल फेरि फर्किन्छ। यस फोनबाट हटाउन यसलाई छोड्नुहोस्।';

  @override
  String get sharingHealthQuarantineRetryHint =>
      'यो सर्कल फेरि लोड गर्ने प्रयास गर्छ';

  @override
  String get sharingHealthQuarantineRetryFailedAnnouncement =>
      'Haven ले अझै यो सर्कल खोल्न सक्दैन।';

  @override
  String get sharingHealthTitleUnrecoverable =>
      'यो सर्कलले यस फोनमा काम गर्न छाडेको छ';

  @override
  String get sharingHealthBodyUnrecoverable =>
      'Haven ले अब यस फोनमा यो सर्कलमा अपडेट पठाउन वा प्राप्त गर्न सक्दैन। तपाईंलाई हटाएर फेरि थप्न यसका कुनै एक एडमिनलाई भन्नुहोस्। यो कसैबाट पनि सम्भव नभए, उही व्यक्तिहरूसँग नयाँ सर्कल बनाउनुहोस्।';

  @override
  String get sharingHealthTitleStalled =>
      'Haven ले यो सर्कलका अपडेट पढ्न सक्दैन';

  @override
  String get sharingHealthBodyStalled =>
      'यो फोनले सर्कलमा भएको एउटा परिवर्तन छुटाएको जस्तो देखिन्छ, र त्यो रिलेहरूमा फेला पार्न सकेन। तपाईंलाई हटाएर फेरि थप्न यसका कुनै एक एडमिनलाई भन्नुहोस्। यो कसैबाट पनि सम्भव नभए, उही व्यक्तिहरूसँग नयाँ सर्कल बनाउनुहोस्।';

  @override
  String get sharingHealthTitlePaused => 'Haven ले यो सर्कल रोकेको छ';

  @override
  String get sharingHealthBodyCollision =>
      'Haven ले यस फोनमा यो सर्कलसँग सम्बन्धित एउटा समस्या भेट्टायो, र तपाईंको स्थान निजी राख्न यससँगको साझेदारी रोक्यो। यो मिलाउने एउटै उपाय सर्कल छोड्नु हो। फेरि सामेल हुन तपाईंलाई नयाँ निमन्त्रणा चाहिन्छ।';

  @override
  String get sharingHealthBodyCannotCheck =>
      'Haven ले यस फोनमा यो सर्कल जाँच्न सकेन, त्यसैले तपाईंको स्थान निजी राख्न यससँगको साझेदारी रोकेको छ। Haven ले आफैँ फेरि जाँच गर्छ।';

  @override
  String get sharingHealthTitleLeaving => 'तपाईं यो सर्कल छोड्दै हुनुहुन्छ';

  @override
  String get sharingHealthBodyLeaving =>
      'Haven ले यो सर्कल छोड्ने काम पूरा नगरेसम्म यससँग केही पनि साझा गरिँदैन। यसमा करिब एक दिन लाग्न सक्छ। काम पूरा भएपछि सर्कल यस फोनबाट हट्छ।';

  @override
  String get sharingHealthBodyRemovalUnmade =>
      'तपाईंले अनुरोध गर्नुभएको हटाउने काम पूरा भएन, त्यसैले तपाईंले हटाउन खोज्नुभएको कुनै पनि व्यक्तिले तपाईंको स्थान नदेखोस् भनेर Haven ले यो सर्कलसँग स्थान साझा गर्न रोकेको छ।';

  @override
  String get sharingHealthBodyRemovalUnmadeNoNotice =>
      'तपाईंले अनुरोध गर्नुभएको हटाउने काम पूरा भएन, त्यसैले तपाईंले हटाउन खोज्नुभएको कुनै पनि व्यक्तिले तपाईंको स्थान नदेखोस् भनेर Haven ले यो सर्कलसँग स्थान साझा गर्न रोकेको छ। अझै सर्कलमा रहेका सदस्य हेर्न सदस्य सूची खोल्नुहोस्।';

  @override
  String get sharingHealthBodyDepartureDue =>
      'कसैले यो सर्कल छोड्नुभयो, तर त्यो प्रक्रिया अझै पूरा भएको छैन। त्यो पूरा नभएसम्म Haven ले यो सर्कलसँग तपाईंको स्थान साझा गर्दैन।';

  @override
  String get sharingHealthTitleBackgroundPaused =>
      'यो सर्कलका लागि पृष्ठभूमि साझेदारी रोकिएको छ';

  @override
  String get sharingHealthBodyAwaitsForeground =>
      'Haven पृष्ठभूमिमा हुँदा यस सर्कलका रिलेहरू बदलिए। नयाँ रिलेमा सर्ने काम Haven खुला रहेको बेला पूरा हुन्छ, वा Haven लाई साझेदारी आफैँ फेरि सुरु गर्ने अनुमति छ भने पृष्ठभूमिमा पनि पूरा हुन्छ। त्यतिन्जेलसम्म यो सर्कलसँग पृष्ठभूमिमा साझेदारी हुँदैन।';

  @override
  String get sharingHealthBodyAwaitingRelays =>
      'यो सर्कलको एउटा परिवर्तन कुनै रिलेले पुष्टि गर्ने प्रतीक्षामा छ। त्यतिन्जेलसम्म Haven ले यो सर्कलमा तपाईंको स्थान पठाउँदैन, र यसबाट आएका नयाँ स्थान पनि देखाउँदैन। एप खुला रहेको बेला Haven ले प्रयास गरिरहन्छ, र Haven लाई साझेदारी आफैँ फेरि सुरु गर्ने अनुमति छ भने पृष्ठभूमिमा पनि प्रयास गरिरहन्छ।';

  @override
  String get sharingHealthTitleRelaysRequireAuth =>
      'यो सर्कलका रिलेहरूले Haven का सन्देश स्वीकार गर्दैनन्';

  @override
  String get sharingHealthBodyRelaysRequireAuth =>
      'यो सर्कलका रिलेहरूले प्रयोगकर्ताको परिचय दिने एपहरूका सन्देश मात्र स्वीकार गर्छन्। सर्कलका सन्देश पठाउँदा Haven ले तपाईंको परिचय दिँदैन, किनभने त्यसो गर्दा ती सन्देश कसले पठाउँछ भन्ने रिलेहरूलाई थाहा हुन्छ। त्यसैले तपाईंको स्थान र तपाईंका परिवर्तन यो सर्कलसम्म पुग्न सक्दैनन्। यी व्यक्तिहरूसँग साझेदारी जारी राख्न नयाँ सर्कल बनाउनुहोस्।';

  @override
  String get sharingHealthBodyAcknowledged =>
      'एउटा रिलेले यो सर्कलको एउटा परिवर्तन स्वीकार गरेको छ, र Haven ले त्यसलाई पूरा गर्दै छ। त्यतिन्जेलसम्म यो सर्कलका अपडेट पर्खिरहन्छन्।';

  @override
  String get sharingHealthBodyStagedWithoutRecord =>
      'यो सर्कलको एउटा परिवर्तन सुरक्षित गर्न सकिएन, त्यसैले त्यो पठाइएन। Haven ले यसलाई मिलाउँछ, ढिलोमा पनि अर्को पटक सुरु हुँदा; त्यतिन्जेलसम्म यो सर्कलका अपडेट पर्खिरहन्छन्।';

  @override
  String get sharingHealthBodyStoredInput =>
      'यो फोनसँग यो सर्कलका केही अपडेट छन्, जसलाई यसले अझै प्रशोधन गर्न सकेको छैन। ती प्रशोधन नभएसम्म Haven ले यो सर्कलसँग तपाईंको स्थान साझा गर्दैन।';

  @override
  String get sharingHealthBodySessionHeld =>
      'Haven ले आफ्नो पछिल्लो जडान अझै बन्द गर्दै छ, त्यसैले स्थान साझेदारी रोकिएको छ। त्यो सकिएपछि साझेदारी फेरि सुरु हुन्छ। आफ्नो फोन पुनः सुरु गर्दा यो अवस्था सधैँ हट्छ।';

  @override
  String get sharingHealthRepairHintAnyMember =>
      'रिलेहरूसँग फेरि जोडिन्छ, तपाईंको स्थान पठाउन पुनः प्रयास गर्छ, र यो सर्कललाई नयाँ इन्क्रिप्शन कुञ्जी पनि दिन सक्छ';

  @override
  String get sharingHealthAttentionAnnouncement =>
      'यो सर्कलको स्थान साझेदारीमा ध्यान चाहिन्छ। कारण हेर्न सर्कल विवरण खोल्नुहोस्।';

  @override
  String changeNoticeArrivedAnnouncement(String circleName) {
    return '$circleName सर्कलमा हालै भएका परिवर्तनबारे एउटा कुरामा तपाईंको ध्यान चाहिन्छ। पढ्न त्यो सर्कलका लागि सर्कल विवरण खोल्नुहोस्।';
  }

  @override
  String get circleDetailsAttentionTooltip => 'सर्कल विवरण, ध्यान चाहिन्छ';

  @override
  String circleRowAttentionSemantics(String circleName) {
    return '$circleName, ध्यान चाहिन्छ';
  }

  @override
  String get changeNoticeHeading => 'यो सर्कलमा भएका परिवर्तनहरू';

  @override
  String get changeNoteRemovalUndone =>
      'यो सर्कलको एउटा परिवर्तन पूरा हुन सकेन। त्यो कसैलाई हटाउने परिवर्तन थियो भने, ती व्यक्ति अझै सर्कलमै हुनुहुन्छ र यससँग साझा गरिएका कुरा देख्न सक्नुहुन्छ।';

  @override
  String get changeNoteChangeUndone =>
      'यो सर्कलको एउटा परिवर्तन पूरा हुन सकेन, त्यसैले केही पनि बदलिएन। त्यो परिवर्तन तपाईंको थियो र अझै चाहिन्छ भने, फेरि गर्नुहोस्।';

  @override
  String get changeNoteMayBeOutOfStep =>
      'यो सर्कलको एउटा परिवर्तन यो फोनलाई थाहै नभई अरूसम्म पुगेको हुन सक्छ, त्यसैले यो फोनको अरूसँग तालमेल नमिलेको हुन सक्छ।';

  @override
  String get changeNoteReinviteOwed =>
      'तपाईंले निमन्त्रणा गर्नुभएको एक जना व्यक्ति यो सर्कलमा सूचीकृत हुनुहुन्छ तर सामेल हुन सक्नुहुन्न, किनभने Haven ले उहाँको निमन्त्रणा पठाउन सक्दैन। उहाँलाई हटाएर फेरि थप्नुहोस्।';

  @override
  String get changeNoteChangeUnrecorded =>
      'यो सर्कलको एउटा परिवर्तन सुरक्षित गर्न सकिएन, त्यसैले त्यो पठाइएन।';

  @override
  String get changeNoteQueuedChangeDropped =>
      'यो सर्कलमा हुन बाँकी रहेको एउटा परिवर्तन रद्द गरियो, किनभने त्यो अब भनिएजस्तै गर्न सम्भव थिएन। त्यो पहिले नै अर्को तरिकाले भइसकेको हुन सक्छ।';

  @override
  String get changeNoteQueuedChangesHeld =>
      'यो सर्कलका केही परिवर्तन अझै हुन बाँकी छन्।';

  @override
  String get changeNoteQueuedRemovalDropped =>
      'तपाईंले यो सर्कलमा अनुरोध गर्नुभएको हटाउने काम पूरा भएन। तपाईंले हटाउन खोज्नुभएको कुनै पनि व्यक्ति अझै सर्कलमा हुन सक्नुहुन्छ।';

  @override
  String get changeNoteChangeWithdrawn =>
      'यो सर्कलमा अर्को सदस्यको परिवर्तन तपाईंको एउटा परिवर्तनको सट्टा लागू भयो, त्यसैले तपाईंको त्यो परिवर्तन भएन। अझै चाहनुहुन्छ भने त्यो फेरि गर्नुहोस्।';

  @override
  String get changeNoteWelcomeOwed =>
      'Haven ले यो सर्कलको एउटा निमन्त्रणा पठाइयो भन्ने पुष्टि गर्न सकेन। ती व्यक्ति सामेल हुनुभएको छैन भने, नयाँ निमन्त्रणा पठाउन उहाँलाई हटाएर फेरि थप्नुहोस्। त्यसले पनि काम गरेन भने, उहाँले निमन्त्रणा प्राप्त गर्न प्रयोग गर्ने रिलेहरू बदल्नुपर्ने हुन सक्छ।';

  @override
  String get changeNoteWelcomeTooLarge =>
      'यो सर्कलको एउटा निमन्त्रणा पठाउन सकिएन, किनभने निमन्त्रणा गरिएको व्यक्तिले निमन्त्रणा प्राप्त गर्ने हरेक रिलेका लागि यसको आकार धेरै ठूलो छ। उहाँलाई फेरि थपेर मात्र यो समस्या हल हुँदैन। पहिले, अझ ठूलो आकारका सन्देश स्वीकार गर्ने कुनै रिलेमा उहाँले निमन्त्रणा प्राप्त गर्न थाल्नुपर्छ। त्यसपछि तपाईं उहाँलाई हटाएर फेरि थप्न सक्नुहुन्छ।';

  @override
  String get changeNoteCircleFull =>
      'यो सर्कलबाट पठाउन बाँकी रहेको एउटा निमन्त्रणा रद्द गरियो, किनभने त्यसले थप्ने सबैका लागि सर्कलमा ठाउँ छैन। कसैलाई पनि थपिएन।';

  @override
  String get changeNoteUnreadLocation =>
      'यो सर्कलमा हालै पठाइएका केही अपडेट यो फोनमा खोल्न सकिएन।';

  @override
  String get changeNoticeStillInCircleLabel => 'अझै सर्कलमा:';

  @override
  String get changeNoticeRemoveAgain => 'फेरि हटाउनुहोस्';

  @override
  String get changeNoticeReviewMembers => 'सदस्यहरू हेर्नुहोस्';

  @override
  String get changeNoticeKeepMembers => 'ती व्यक्तिलाई सर्कलमै राख्नुहोस्';

  @override
  String get changeNoticeKeepConfirmTitle => 'ती व्यक्तिलाई सर्कलमै राख्ने?';

  @override
  String get changeNoticeKeepConfirmBody =>
      'यो हटाउने कामको कारणले Haven ले अब यो सर्कलसँग साझेदारी रोक्ने छैन। तपाईंले हटाउन खोज्नुभएको र अझै सर्कलमा रहेको कुनै पनि व्यक्ति सर्कलमै रहनुहुन्छ, र Haven ले यो सर्कलसँग तपाईंको स्थान साझा गर्दा जहिले पनि त्यो देख्न सक्नुहुन्छ।';

  @override
  String get changeNoticeKeepConfirmAction => 'सर्कलमै राख्नुहोस्';

  @override
  String circleMemberLastSeenMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'पछिल्लो स्थान $countString मिनेट अघि',
      one: 'पछिल्लो स्थान १ मिनेट अघि',
    );
    return '$_temp0';
  }

  @override
  String get mapThisLocation => 'यो स्थान';

  @override
  String get mapMemberFallbackName => 'सदस्य';

  @override
  String mapOpenInAppleMapsTitle(String label) {
    return '$label लाई Apple Maps मा खोल्ने?';
  }

  @override
  String get mapOpenInAppleMapsBody =>
      'नक्साको निर्देशांक मात्र Apple Maps मा पठाइन्छ, कहिल्यै नाम वा परिचय होइन।';

  @override
  String get mapOpenInAppleMapsConfirm => 'Apple Maps मा खोल्नुहोस्';

  @override
  String get mapOpenMapsError => 'Maps खोल्न सकिएन';

  @override
  String get mapControlsZoomIn => 'जुम इन गर्नुहोस्';

  @override
  String get mapControlsZoomOut => 'जुम आउट गर्नुहोस्';

  @override
  String get mapControlsRecenter => 'पुनः केन्द्रित गर्नुहोस्';

  @override
  String get mapControlsRecenterFab => 'मेरो स्थानमा पुनः केन्द्रित गर्नुहोस्';

  @override
  String get mapAttributionCreditsButton => 'नक्सा क्रेडिट र इजाजतपत्र';

  @override
  String get userLocationMarkerSemantics => 'तपाईंको स्थान मार्कर';

  @override
  String userLocationMarkerApproximateSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'तपाईंको अनुमानित स्थान, $countString मिनेट अघिको',
      one: 'तपाईंको अनुमानित स्थान, १ मिनेट अघिको',
      zero: 'तपाईंको अनुमानित स्थान, एक मिनेटभन्दा कम समय अघिको',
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
      other: '$countString मिनेट अघि',
      one: '१ मिनेट अघि',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerNamedSemantics(String name) {
    return '$name सदस्य मार्कर';
  }

  @override
  String get memberMarkerGenericSemantics => 'सदस्य मार्कर';

  @override
  String memberMarkerLastSeenSemantics(String base, String age) {
    return '$base, अन्तिम पटक देखिएको $age';
  }

  @override
  String memberMarkerOffScreenSemantics(String name, String direction) {
    return '$name स्क्रिनबाहिर $directionतिर छन्, हेर्न ट्याप गर्नुहोस्';
  }

  @override
  String memberMarkerOffScreenGenericSemantics(String direction) {
    return 'एक सदस्य स्क्रिनबाहिर $directionतिर छन्, हेर्न ट्याप गर्नुहोस्';
  }

  @override
  String get compassNorth => 'उत्तर';

  @override
  String get compassNorthEast => 'उत्तर-पूर्व';

  @override
  String get compassEast => 'पूर्व';

  @override
  String get compassSouthEast => 'दक्षिण-पूर्व';

  @override
  String get compassSouth => 'दक्षिण';

  @override
  String get compassSouthWest => 'दक्षिण-पश्चिम';

  @override
  String get compassWest => 'पश्चिम';

  @override
  String get compassNorthWest => 'उत्तर-पश्चिम';

  @override
  String get commonAdd => 'थप्नुहोस्';

  @override
  String get addRelaySheetTitleInbox => 'इनबक्स रिले थप्नुहोस्';

  @override
  String get addRelaySheetTitleKeyPackage => 'KeyPackage रिले थप्नुहोस्';

  @override
  String get addRelaySheetTitleProfile => 'प्रोफाइल रिले थप्नुहोस्';

  @override
  String get addRelaySheetHint => 'wss://relay.example.com';

  @override
  String get addRelaySheetPasteTooltip => 'क्लिपबोर्डबाट टाँस्नुहोस्';

  @override
  String get addRelaySheetErrorEmpty => 'रिले ठेगाना लेख्नुहोस्।';

  @override
  String get addRelaySheetErrorInsecureScheme =>
      'यस रिलेमा जाने ट्राफिक इन्क्रिप्ट होस् भनेर wss:// प्रयोग गर्नुहोस्।';

  @override
  String get addRelaySheetErrorHasCredentials =>
      'रिले URL मा प्रमाणहरू हुनु हुँदैन।';

  @override
  String get addRelaySheetErrorInvalidFormat =>
      'wss://relay.example.com जस्तो रिले ठेगाना लेख्नुहोस्।';

  @override
  String get avatarSemanticsLabel => 'प्रयोगकर्ता अवतार';

  @override
  String avatarSemanticsFor(String initials) {
    return '$initials का लागि';
  }

  @override
  String get avatarSemanticsOnline => 'अनलाइन';

  @override
  String get avatarSemanticsOffline => 'अफलाइन';
}
