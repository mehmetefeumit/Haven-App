// ignore: unused_import
import 'package:intl/intl.dart' as intl;
import 'app_localizations.dart';

// ignore_for_file: type=lint

/// The translations for Spanish Castilian (`es`).
class AppLocalizationsEs extends AppLocalizations {
  AppLocalizationsEs([String locale = 'es']) : super(locale);

  @override
  String get appearanceTitle => 'Apariencia';

  @override
  String get appearanceThemeHeader => 'Tema';

  @override
  String get appearanceThemeSystem => 'Predeterminado del sistema';

  @override
  String get appearanceThemeSystemSubtitle =>
      'Coincidir con la configuración de tu dispositivo';

  @override
  String get appearanceThemeLight => 'Claro';

  @override
  String get appearanceThemeLightSubtitle => 'Usar siempre el tema claro';

  @override
  String get appearanceThemeDark => 'Oscuro';

  @override
  String get appearanceThemeDarkSubtitle => 'Usar siempre el tema oscuro';

  @override
  String get appearanceLanguageTitle => 'Idioma';

  @override
  String get languageSystemDefault => 'Predeterminado del sistema';

  @override
  String get commonTryAgain => 'Reintentar';

  @override
  String get commonDismiss => 'Descartar';

  @override
  String get commonSettings => 'Ajustes';

  @override
  String get commonInvitations => 'Invitaciones';

  @override
  String commonPendingInvitations(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString invitaciones pendientes',
      many: '$countString invitaciones pendientes',
      one: '$countString invitación pendiente',
    );
    return '$_temp0';
  }

  @override
  String get commonBack => 'Atrás';

  @override
  String get commonContinue => 'Continuar';

  @override
  String get commonSkip => 'Omitir';

  @override
  String get commonRetry => 'Reintentar';

  @override
  String onboardingStepOf(int current, int total) {
    final intl.NumberFormat currentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String currentString = currentNumberFormat.format(current);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Paso $currentString de $totalString';
  }

  @override
  String get onboardingAppName => 'Haven';

  @override
  String get onboardingWelcomeHeadline =>
      'Compartir ubicación de forma privada y resistente a la censura.';

  @override
  String get onboardingWelcomeCta => 'Empezar';

  @override
  String get onboardingValueProp1Title => 'Solo tus círculos pueden verte';

  @override
  String get onboardingValueProp2Title => 'Nadie puede cerrarlo';

  @override
  String get onboardingValueProp3Title => 'No necesitas cuenta';

  @override
  String get onboardingValueProp1Summary =>
      'Se cifra en tu dispositivo, así solo los círculos que elijas pueden leerla. Ni siquiera los relés que la transportan.';

  @override
  String get onboardingValueProp2Summary =>
      'Sin servidor central. Funciona con relés independientes. Muchas personas los gestionan, así que ninguna empresa puede apagarlo.';

  @override
  String get onboardingValueProp3Summary =>
      'Sin correo, teléfono ni registro. Tu clave secreta nunca sale de tu teléfono. Quédate con el nombre anónimo que elige Haven o escribe el tuyo.';

  @override
  String get onboardingCreateIdentityTitle => 'Crea tu identidad';

  @override
  String get onboardingCreateIdentityCta => 'Crear mi identidad';

  @override
  String get onboardingCreateIdentityLoading => 'Preparándolo todo…';

  @override
  String get onboardingFinishingSetup => 'Terminando la configuración…';

  @override
  String get onboardingFinishSetupError =>
      'No se pudo terminar de configurar tu cuenta. Comprueba tu conexión e inténtalo de nuevo.';

  @override
  String get onboardingFinishSetupClockError =>
      'No se pudo terminar de configurar tu cuenta, porque hay relés que rechazan la hora de este teléfono. Activa la fecha y la hora automáticas en los ajustes del sistema y, después, vuelve a intentarlo.';

  @override
  String get onboardingCreateIdentityImportPrompt => '¿Ya tienes una clave?';

  @override
  String get onboardingCreateIdentityImportLink => 'Impórtala en su lugar';

  @override
  String get onboardingCreateIdentityError =>
      'Algo salió mal al crear tu identidad. Inténtalo de nuevo.';

  @override
  String get onboardingImportTitle => 'Importa tu clave existente';

  @override
  String get onboardingImportBody =>
      'Pega la clave secreta que respaldaste desde otra app compatible con Haven.';

  @override
  String get onboardingImportHint => 'nsec1…';

  @override
  String get onboardingImportCta => 'Importar';

  @override
  String get onboardingImportLoading => 'Importando…';

  @override
  String get onboardingImportInvalid =>
      'Eso no parece una clave secreta válida. Compruébala e inténtalo de nuevo.';

  @override
  String get onboardingImportError =>
      'No pudimos importar esa clave. Compruébala e inténtalo de nuevo.';

  @override
  String get onboardingDisplayNameHint => 'p. ej., Alex';

  @override
  String get onboardingDisplayNameError =>
      'No se pudo guardar ese nombre. Inténtalo de nuevo.';

  @override
  String get onboardingPhotoNotSaved =>
      'No se ha podido guardar tu foto. Puedes añadirla más tarde en Ajustes, dentro de Identidad.';

  @override
  String get onboardingAddPhotoOptional => 'Añadir una foto (opcional)';

  @override
  String get commonCancel => 'Cancelar';

  @override
  String get commonOpenSettings => 'Abrir ajustes';

  @override
  String get settingsTitle => 'Ajustes';

  @override
  String get settingsIdentityTitle => 'Identidad';

  @override
  String get settingsRelaysTitle => 'Relés';

  @override
  String get settingsLocationTitle => 'Ubicación';

  @override
  String get settingsLocationSubtitleOn =>
      'Compartir en segundo plano activado';

  @override
  String get settingsLocationSubtitleOff => 'Solo mientras Haven está abierto';

  @override
  String get settingsMapStyleTitle => 'Estilo del mapa';

  @override
  String get settingsAboutTitle => 'Acerca de';

  @override
  String get diagnosticReportTitle => 'Informe de diagnóstico';

  @override
  String get diagnosticReportIntro =>
      'Un breve resumen de cómo funcionan el uso compartido, las invitaciones y los relés en este dispositivo, para que lo añadas a un informe de errores. El informe en sí está en inglés para que el equipo de Haven pueda leerlo.';

  @override
  String get diagnosticReportPrivacy =>
      'El informe no contiene nombres, ubicaciones, claves ni direcciones de relés. Haven nunca lo envía a ningún sitio: tú decides quién lo ve.';

  @override
  String get diagnosticReportBuilding => 'Preparando el informe';

  @override
  String get diagnosticReportCopy => 'Copiar informe';

  @override
  String get diagnosticReportCopied => 'Informe copiado';

  @override
  String get settingsDebugOverlayTitle =>
      'Superposición de registro de depuración';

  @override
  String get settingsDebugOverlaySubtitle =>
      'Mostrar la salida del registro en pantalla';

  @override
  String get relaySettingsTitle => 'Relés';

  @override
  String get relaySettingsNoIdentityTitle => 'Sin identidad';

  @override
  String get relaySettingsNoIdentityMessage =>
      'Crea primero una identidad para gestionar los relés.';

  @override
  String get relaySettingsLoadIdentityError =>
      'No se pudo cargar la identidad.';

  @override
  String get relaySettingsInboxTitle => 'Mis relés de bandeja de entrada';

  @override
  String get relaySettingsKeyPackageTitle => 'Mis relés de KeyPackage';

  @override
  String get relaySettingsProfileTitle => 'Mis relés de perfil';

  @override
  String get relaySettingsProfileUnderflowTitle =>
      'Consultas de perfil en pausa';

  @override
  String get relaySettingsProfileUnderflowMessage =>
      'No quedan suficientes relés de perfil, así que los nombres y las fotos de los miembros dejarán de actualizarse.';

  @override
  String get relaySettingsProfileUnderflowRestoreButton =>
      'Restaurar relés de perfil predeterminados';

  @override
  String get relaySettingsLoadRelaysError => 'No se pudieron cargar los relés.';

  @override
  String get relaySettingsAddRelay => 'Añadir relé';

  @override
  String get relaySettingsRestoreDefaults => 'Restaurar predeterminados';

  @override
  String get relaySettingsAddRelayError => 'No se pudo añadir el relé.';

  @override
  String get relaySettingsRemoveRelayError => 'No se pudo quitar el relé.';

  @override
  String get relaySettingsRestoreTitle =>
      '¿Restaurar los relés predeterminados?';

  @override
  String relaySettingsRestoreBody(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Tus $countString relés actuales se reemplazarán por los predeterminados de Haven. Esto no se puede deshacer.',
      many:
          'Tus $countString relés actuales se reemplazarán por los predeterminados de Haven. Esto no se puede deshacer.',
      one:
          'Tu $countString relé actual se reemplazará por los predeterminados de Haven. Esto no se puede deshacer.',
    );
    return '$_temp0';
  }

  @override
  String get relaySettingsRestoreConfirm => 'Restaurar';

  @override
  String get relaySettingsRestoreSuccess => 'Predeterminados restaurados.';

  @override
  String get relaySettingsRestoreError =>
      'No se pudieron restaurar los predeterminados.';

  @override
  String relaySettingsRemoveTooltip(String url) {
    return 'Quitar $url';
  }

  @override
  String get relaySettingsStatusChecking => 'Comprobando';

  @override
  String relaySettingsKindLine(String kind, String status) {
    return '$kind: $status';
  }

  @override
  String get relaySettingsKindKeyPackage => 'KeyPackage';

  @override
  String get relaySettingsKindRelayList => 'Lista de relés';

  @override
  String get relaySettingsKindInboxList => 'Lista de bandeja de entrada';

  @override
  String get relaySettingsPresencePublished => 'Al día';

  @override
  String get relaySettingsPresenceMissing => 'Falta';

  @override
  String get relaySettingsPresenceOutdated => 'Versión antigua';

  @override
  String get relaySettingsLookupTitle => 'Relés de búsqueda';

  @override
  String get relaySettingsPublishingHeld =>
      'Haven no publicará tus ajustes de relés ni tu clave de invitación hasta que respondas al aviso sobre los ajustes de relés';

  @override
  String get relaySettingsStatusNotChecked => 'Sin comprobar';

  @override
  String get relaySettingsPresencePublishing => 'Publicando…';

  @override
  String get relaySettingsPresenceRefused => 'El relé se negó';

  @override
  String get relaySettingsPresenceUnconfirmed => 'El relé no confirmó';

  @override
  String get relaySettingsPresenceNoAnswer => 'No se pudo comprobar';

  @override
  String get relaySettingsPresenceHeld => 'En pausa';

  @override
  String relaySettingsInfoTooltip(String section) {
    return 'Información sobre $section';
  }

  @override
  String get relaySettingsInboxInfoWhat =>
      'Cuando alguien te invita a un círculo, la invitación se entrega en estos relés. Los relés son servidores independientes que hacen llegar los mensajes. Haven los revisa en busca de invitaciones nuevas.';

  @override
  String get relaySettingsInboxInfoKeeps =>
      'Haven guarda aquí tu lista de bandeja de entrada. Es una nota pública breve que indica qué relés son tu bandeja de entrada, para que los demás sepan adónde enviarte invitaciones. También se envía una copia a los relés de búsqueda que aparecen más abajo en esta página. Las invitaciones van selladas para que solo tú puedas abrirlas.';

  @override
  String get relaySettingsInboxInfoMissing =>
      'Quienes usan Haven buscan tu lista de bandeja de entrada en los relés de búsqueda, y otras apps pueden buscarla en tus propios relés, así que Haven guarda una copia en los dos sitios. Cada fila indica si ese relé tiene la versión actual.';

  @override
  String get relaySettingsInboxInfoActions =>
      'Puedes añadir relés en los que confíes y quitar los que ya no quieras. Haven no te dejará quitar el último relé de esta lista. Cada relé de esta lista es público: cualquiera puede verlo en tu lista de bandeja de entrada. Cuando quitas un relé, Haven le pide que borre tu lista anterior.';

  @override
  String get relaySettingsInboxInfoTechnical =>
      'Para quien sienta curiosidad técnica: tu lista de bandeja de entrada es un evento de Nostr de kind 10050, y las invitaciones llegan como eventos gift wrap de kind 1059.';

  @override
  String get relaySettingsKeyPackageInfoWhat =>
      'Para añadirte a un círculo, quien te invita necesita tu clave de invitación, llamada KeyPackage. Haven la guarda en estos relés para que los demás puedan invitarte aunque tu teléfono esté apagado.';

  @override
  String get relaySettingsKeyPackageInfoKeeps =>
      'Haven guarda aquí dos cosas: tu KeyPackage y tu lista de relés, una nota pública breve que indica qué relés tienen tu KeyPackage. También se envía una copia de la lista de relés a los relés de búsqueda. Tu KeyPackage solo se envía a los relés de esta lista. Cuando se ha usado, Haven lo reemplaza por uno nuevo, y además lo renueva de vez en cuando.';

  @override
  String get relaySettingsKeyPackageInfoMissing =>
      'Cada fila indica si ese relé tiene tu KeyPackage y tu lista de relés actuales. Si a un relé le falta tu KeyPackage, o tiene uno antiguo que Haven ya ha reemplazado, es posible que quienes lo busquen ahí no puedan invitarte.';

  @override
  String get relaySettingsKeyPackageInfoActions =>
      'Puedes añadir o quitar relés. Haven no te dejará quitar el último relé de esta lista. Cada relé de esta lista es público: cualquiera puede verlo en tu lista de relés. Cuando quitas un relé, Haven le pide que borre tu lista de relés anterior.';

  @override
  String get relaySettingsKeyPackageInfoTechnical =>
      'Para quien sienta curiosidad técnica: el KeyPackage es un evento de Marmot de kind 30443, y la lista de relés es un evento NIP-65 de kind 10002.';

  @override
  String get relaySettingsProfileInfoWhat =>
      'Cuando guardas un nombre o una foto, Haven envía tu perfil público a estos relés. Haven también consulta aquí los nombres y las fotos de los demás miembros.';

  @override
  String get relaySettingsProfileInfoKeeps =>
      'Cualquiera puede consultar tu perfil en estos relés. La foto en sí se guarda en un servidor de fotos aparte, y tu perfil contiene su dirección web.';

  @override
  String get relaySettingsProfileInfoPrivacy =>
      'Haven solo envía tu perfil a estos relés, que mantiene separados de los relés que llevan tus invitaciones. Como tu perfil es público, otras apps pueden copiarlo en otros sitios. Haven guarda esta lista en tu teléfono y nunca la publica. Si un relé de aquí también lleva tu otro tráfico de Haven, aparece marcado con una advertencia.';

  @override
  String get relaySettingsProfileInfoActions =>
      'Puedes añadir relés. Los relés de perfil integrados de Haven no se pueden quitar, porque Haven siempre los vuelve a añadir. Esta sección no muestra ningún símbolo por relé; tu página de Identidad muestra el perfil que guardaste.';

  @override
  String get relaySettingsProfileInfoTechnical =>
      'Para quien sienta curiosidad técnica: tu perfil es un evento de Nostr de kind 0, y la foto se guarda en un servidor Blossom.';

  @override
  String get relaySettingsLookupInfoWhat =>
      'Los relés de búsqueda son relés públicos muy conocidos en los que las apps buscan los relés de una persona cuando solo conocen su cuenta. Los eligió Haven y son los mismos para todos los que usan Haven. Haven también los usa para encontrar a las personas que invitas.';

  @override
  String get relaySettingsLookupInfoKeeps =>
      'Para que alguien que solo conoce tu cuenta pueda invitarte igualmente, Haven copia aquí tu lista de bandeja de entrada y tu lista de relés, sin cambios. Si esas listas nombran un relé privado, ese nombre también es visible aquí. En esta función, Haven solo copia aquí esas dos listas. Algunos relés de búsqueda son también relés de bandeja de entrada y de KeyPackage predeterminados de Haven; mientras estén en tus listas, también guardan lo que describen esas secciones.';

  @override
  String get relaySettingsLookupInfoMissing =>
      'Cada fila indica si ese relé tiene la versión actual de las dos listas. Si a un relé de búsqueda le faltan las listas o tiene versiones antiguas, es posible que quienes busquen ahí no te encuentren. Un relé puede aparecer en más de una sección; cada sección muestra solo lo que necesita esa función.';

  @override
  String get relaySettingsLookupInfoActions =>
      'Esta lista viene integrada en Haven, así que no puedes cambiarla aquí. Tú controlas las listas de bandeja de entrada y de KeyPackage de arriba.';

  @override
  String get relaySettingsLookupInfoTechnical =>
      'Para quien sienta curiosidad técnica: Haven copia tus eventos de kind 10050 y kind 10002 a estos relés; el kind 30443 solo va a tus relés de KeyPackage.';

  @override
  String get relaySettingsLegendTitle => 'Qué significan los símbolos';

  @override
  String get relaySettingsLegendCurrent =>
      'Al día: este relé tiene la versión actual.';

  @override
  String get relaySettingsLegendPublishing =>
      'Publicando: Haven ya hizo el envío y espera la confirmación del relé.';

  @override
  String get relaySettingsLegendChecking =>
      'Comprobando o sin comprobar: Haven está preguntando al relé qué tiene, o aún no le ha preguntado.';

  @override
  String get relaySettingsLegendNotOnRelay =>
      'Aún no está en este relé: falta, es una versión antigua, el relé se negó o el relé no confirmó. Toca un símbolo para ver cuál de estos casos es. Haven hace una comprobación cada vez que se inicia. Mientras está abierto, también comprueba tu KeyPackage aproximadamente cada 10 minutos y tus listas aproximadamente cada 30 minutos. Si al relé aún le hace falta, Haven vuelve a hacer el envío. Si un relé se negó a aceptar tu KeyPackage o no lo confirmó, puede que Haven espere más tiempo antes de volver a enviarlo. Haven también puede enviar tu KeyPackage en segundo plano cuando Haven tiene permitido reanudar por sí solo el uso compartido. Si uno de tus relés sigue mostrando esto, puedes reemplazarlo.';

  @override
  String get relaySettingsLegendKeyPackageClock =>
      'Si el reloj de este teléfono iba adelantado cuando se creó tu KeyPackage, puede que al principio otras personas no puedan invitarte, aunque tu KeyPackage aparezca al día en un relé. Puede que tengan que esperar hasta que la fecha y la hora reales lleguen a las que marcaba este teléfono entonces.';

  @override
  String get relaySettingsLegendNoAnswer =>
      'No se pudo comprobar: el relé no respondió, quizá porque estás sin conexión o porque está caído. Haven vuelve a preguntar en su próxima comprobación.';

  @override
  String get relaySettingsLegendHeld =>
      'En pausa: Haven no está publicando esto por ahora. Una nota en esta página indica el motivo.';

  @override
  String get relaySettingsHeldNoRelays =>
      'Haven no tiene dónde publicar una lista de arriba que no tenga relés. Restaura los predeterminados en cada lista vacía para volver a publicarla.';

  @override
  String get relaySettingsHeldNotYetPublished =>
      'Haven aún no ha publicado una de tus listas de relés. Lo hará en su próxima comprobación.';

  @override
  String relaySettingsCheckSettled(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Comprobación de relés terminada. No se ha confirmado que $count relés estén al día.',
      many:
          'Comprobación de relés terminada. No se ha confirmado que $count relés estén al día.',
      one:
          'Comprobación de relés terminada. No se ha confirmado que un relé esté al día.',
      zero: 'Comprobación de relés terminada. Todo está al día.',
    );
    return '$_temp0';
  }

  @override
  String relaySettingsAddedRelayUpToDate(String relay) {
    return '$relay está al día.';
  }

  @override
  String relaySettingsAddedRelayNotUpToDate(String relay) {
    return 'No se ha confirmado que $relay esté al día. Su fila indica el motivo.';
  }

  @override
  String get relaySettingsEmptyTitle => 'No hay relés configurados';

  @override
  String get relaySettingsEmptyMessage =>
      'Necesitas al menos un relé para que otros puedan localizarte. Toca abajo para restaurar los predeterminados de Haven.';

  @override
  String get relaySettingsProfileContaminationTooltip =>
      'También lleva otro tráfico de Haven';

  @override
  String relaySettingsProfileContaminationSemantics(String url) {
    return 'Advertencia: $url también lleva tu otro tráfico de Haven, así que este relé podría vincular tu perfil con ese tráfico';
  }

  @override
  String get relaySettingsInboxRefused =>
      'Este relé no permitió que Haven leyera tus invitaciones. Quítalo o añade otro relé.';

  @override
  String get relaySettingsInboxRefusedTooltip =>
      'No permitió que Haven leyera las invitaciones';

  @override
  String relaySettingsInboxRefusedSemantics(String url) {
    return 'Advertencia: $url no permitió que Haven leyera tus invitaciones';
  }

  @override
  String get relaySettingsInboxAllRefusedTitle =>
      'Ninguno de tus relés de bandeja de entrada permitió que Haven leyera tus invitaciones';

  @override
  String get relaySettingsInboxAllRefusedMessage =>
      'Las invitaciones que te envíen no te llegarán hasta que uno de tus relés de bandeja de entrada permita que Haven las lea. Restaura los predeterminados o añade otro relé.';

  @override
  String get locationSettingsTitle => 'Ubicación';

  @override
  String get locationSettingsDisabledSnack =>
      'Compartir en segundo plano desactivado';

  @override
  String get locationSettingsEnabledSnack =>
      'Compartir en segundo plano activado';

  @override
  String get locationSettingsNotificationDeniedSnack =>
      'Compartir en segundo plano necesita una notificación para que Android lo mantenga activo. Por ahora está desactivado. Activa las notificaciones de Haven para habilitarlo.';

  @override
  String get locationSettingsBatteryOptSnack =>
      'Activado. La optimización de batería puede pausar el uso compartido en algunos teléfonos. Excluye Haven de la optimización de batería para que sea fiable.';

  @override
  String get locationSettingsBatteryOptNote =>
      'La optimización de batería sigue activada para Haven. Algunos teléfonos la usan para detener el uso compartido en segundo plano sin avisar. Excluye Haven para que el uso compartido siga siendo fiable.';

  @override
  String get locationSettingsAndroidBackgroundRestrictedNote =>
      'Android está restringiendo el uso de batería de Haven en segundo plano, así que el uso compartido puede detenerse y es posible que no vuelva a empezar por sí solo. Puedes cambiarlo en los ajustes de la app de Haven, en el apartado de batería.';

  @override
  String get locationSettingsIosBackgroundRefreshNote =>
      'La actualización en segundo plano está desactivada para Haven, así que es posible que iOS no vuelva a iniciar Haven en segundo plano después de que se cierre.';

  @override
  String get locationSettingsIosLowPowerNote =>
      'El modo de bajo consumo está activado. Este modo pausa la actualización en segundo plano, así que es posible que iOS no vuelva a iniciar Haven en segundo plano hasta que se desactive el modo de bajo consumo.';

  @override
  String get locationSettingsErrorSnack => 'Algo salió mal';

  @override
  String get locationSettingsIntro =>
      'Haven comparte tu ubicación con tus círculos mientras la app está abierta. Activa esto y tus círculos la seguirán viendo mientras Haven está en segundo plano. Deslizar Haven fuera del selector de apps no desactiva este ajuste; solo lo hace el interruptor de abajo.';

  @override
  String get locationSettingsIntroAndroid =>
      'El uso compartido continúa aunque deslices Haven fuera del selector de apps. Después de que el teléfono se reinicie con normalidad o Haven se actualice, el uso compartido vuelve a empezar por sí solo si Haven puede usar tu ubicación todo el tiempo (en Android 10 o versiones anteriores, basta con que pueda usar tu ubicación). Si no puede, o si el teléfono se apaga de repente o sufre un fallo, el uso compartido sigue detenido y Haven muestra una notificación que puedes tocar para reanudarlo. Haven muestra esa notificación solo una vez por cada motivo, no todas las veces. Si usas en Haven las opciones «Detener» o «Forzar detención» de Android, el uso compartido sigue detenido hasta que abras Haven.';

  @override
  String get locationSettingsIntroAndroidNoUpdateResume =>
      'El uso compartido continúa aunque deslices Haven fuera del selector de apps. Después de que el teléfono se reinicie con normalidad, el uso compartido vuelve a empezar por sí solo si Haven puede usar tu ubicación todo el tiempo. Si no puede, si Haven se actualiza o si el teléfono se apaga de repente o sufre un fallo, el uso compartido sigue detenido y Haven muestra una notificación que puedes tocar para reanudarlo. Haven muestra esa notificación solo una vez por cada motivo, no todas las veces. Si usas en Haven las opciones «Detener» o «Forzar detención» de Android, el uso compartido sigue detenido hasta que abras Haven.';

  @override
  String get locationSettingsIntroIos =>
      'Con la ubicación en «Siempre», el uso compartido puede volver a empezar por sí solo después de que Haven se cierre, aunque no te hayas movido; iOS decide cuándo, así que no está garantizado. iOS puede reactivar Haven después de que te hayas movido unos cientos de metros, y también cuando actualiza las apps en segundo plano. Si deslizas Haven para cerrarlo, el uso compartido puede volver a empezar por sí solo de todos modos, pero iOS suele esperar a que te hayas movido unos cientos de metros. Después de que el teléfono se reinicie, esto solo ocurre cuando también lo hayas desbloqueado. Con «Cuando se use la app», el uso compartido se detiene cuando Haven se cierra y vuelve a empezar cuando lo abres.';

  @override
  String get locationSettingsToggleTitle => 'Compartir en segundo plano';

  @override
  String get locationSettingsToggleSubtitle =>
      'Seguir compartiendo mientras Haven esté en segundo plano';

  @override
  String get locationSettingsIosLimitedNote =>
      'El uso compartido sigue funcionando en segundo plano con tu permiso actual, y mientras lo hace, iOS muestra su barra azul de ubicación en la parte superior de la pantalla. Si Haven se cierra, el uso compartido se detiene hasta que vuelvas a abrirlo. Con «Siempre» para Haven en Ajustes, el uso compartido puede volver a empezar por sí solo después de que Haven se cierre, aunque no te hayas movido; iOS decide cuándo. Con «Siempre», iOS puede mostrar su flecha de ubicación en la barra de estado en lugar de esa barra.';

  @override
  String get locationSettingsResumeConsentNote =>
      'El uso compartido en segundo plano está activado. Si se detiene, por ejemplo al reiniciarse el teléfono, Haven no volverá a iniciarlo por sí solo hasta que aceptes el aviso actualizado sobre el uso compartido en segundo plano.';

  @override
  String get locationSettingsResumeConsentAction => 'Revisar aviso';

  @override
  String locationSettingsAndroidAllTimeNote(String optionLabel) {
    return 'El permiso de ubicación de Haven no está configurado como «$optionLabel», así que el uso compartido no volverá a empezar por sí solo después de que el teléfono se reinicie o Haven se actualice. En ese caso, seguirá detenido hasta que abras Haven. Haven te lo recordará con una notificación solo la primera vez.';
  }

  @override
  String get locationSettingsAndroidAllTimeAction => 'Cambiar permiso';

  @override
  String get locationBackgroundAllTimeOptionFallback =>
      'Permitir todo el tiempo';

  @override
  String get locationSettingsAndroidHeader =>
      'Ajustes del sistema para mayor fiabilidad';

  @override
  String get locationSettingsAndroidNotification =>
      'Haven necesita una notificación persistente para que Android mantenga vivo el servicio en segundo plano. Si denegaste el permiso de notificaciones, abre Ajustes y permite las notificaciones de Haven.';

  @override
  String get locationSettingsAndroidBattery =>
      'Para compartir en segundo plano de forma fiable, excluye también Haven de la optimización de batería. Ve a Ajustes → Aplicaciones → Haven → Batería → Sin restricciones.';

  @override
  String get locationSettingsAndroidVendors =>
      'En dispositivos Samsung, quita Haven de «Aplicaciones inactivas» (Mantenimiento del dispositivo → Batería → Límites de uso en segundo plano). En Xiaomi, activa el inicio automático para Haven.';

  @override
  String get locationSettingsIosGuidance =>
      'Mientras compartir en segundo plano está activado, Haven mantiene una sesión de ubicación para que tus círculos sigan viéndote.';

  @override
  String get locationSettingsIosIndicatorArrow =>
      'iOS muestra su flecha de ubicación en la barra de estado mientras Haven usa tu ubicación, y después mantiene esa misma flecha junto a Haven en los ajustes de Localización durante un tiempo.';

  @override
  String get locationSettingsIosIndicatorBar =>
      'Con tu permiso «Siempre», iOS muestra su barra azul de ubicación en la parte superior de la pantalla mientras Haven usa tu ubicación.';

  @override
  String get locationDisclosureTitle => 'Compartir tu ubicación';

  @override
  String get locationDisclosureWhy =>
      'Haven muestra tu ubicación en tiempo real a las personas de los círculos que elijas, y a ti te muestra su ubicación en el mapa. Para eso, Haven necesita permiso para usar la ubicación precisa de tu dispositivo.';

  @override
  String get locationDisclosureHow =>
      'Tu ubicación se cifra de extremo a extremo en tu dispositivo, así que solo los miembros de los círculos que elijas pueden leerla; Haven no. Haven no tiene servidores propios: tus actualizaciones cifradas pasan por relés independientes que gestionan otras personas. Esos relés ven tu dirección de red, pero nunca dónde estás. Para dibujar el mapa, Haven le pide a Stadia Maps las zonas que rodean tu ubicación y la de tu círculo, así que Stadia Maps sabe más o menos dónde es eso, pero nunca tu nombre, ni tu clave, ni quién está en tus círculos. Stadia Maps afirma que no vende ni intercambia información personal, que no instala cookies en tu dispositivo y que conserva los registros de sus servidores unas dos semanas: es su propia política, y Haven no puede hacerla cumplir.';

  @override
  String get locationDisclosureSharing =>
      'Mientras Haven está abierto y estás en un círculo, tu ubicación se envía automáticamente cada pocos minutos. No hay forma de pausarlo. Para dejar de compartir con un círculo, sal de él.';

  @override
  String get locationDisclosureBackgroundAndroid =>
      'Esta app usa datos de ubicación para permitir el uso compartido con tus círculos incluso cuando la app está cerrada o no está en uso.';

  @override
  String get locationDisclosureBackgroundIos =>
      'Esta app usa datos de ubicación para permitir el uso compartido con tus círculos incluso cuando Haven está en segundo plano y no lo estás usando. Si la ubicación está en «Siempre», el uso compartido puede volver a empezar por sí solo después de que Haven se cierre, aunque no te hayas movido; iOS decide cuándo, así que no está garantizado. iOS puede reactivar Haven después de que te hayas movido unos cientos de metros, y también cuando actualiza las apps en segundo plano. Si deslizas Haven para cerrarlo, el uso compartido puede volver a empezar por sí solo de todos modos, pero iOS suele esperar a que te hayas movido unos cientos de metros. Después de un reinicio, esto solo ocurre cuando también hayas desbloqueado el teléfono. Con «Cuando se use la app», el uso compartido se detiene cuando Haven se cierra y sigue detenido hasta que vuelvas a abrirlo.';

  @override
  String get locationDisclosureManage =>
      'Puedes desactivar el uso compartido en segundo plano cuando quieras, en Ajustes → Ubicación.';

  @override
  String get locationDisclosureAgree => 'Aceptar';

  @override
  String get locationDisclosureNotNow => 'Ahora no';

  @override
  String get locationDisclosureUpdateLead =>
      'Hubo cambios en el uso compartido en segundo plano desde que lo activaste. Ahora Haven puede volver a compartir por sí solo después de que el uso compartido se haya detenido, por ejemplo tras reiniciarse el teléfono, en los casos que se describen a continuación. Si eliges «Ahora no», el uso compartido en segundo plano sigue funcionando como antes, pero una vez que se detenga, seguirá detenido hasta que abras Haven.';

  @override
  String locationBackgroundAllTimeStep(String optionLabel) {
    return 'A continuación, en la pantalla que abra Android, configura el permiso de ubicación de Haven como «$optionLabel» para que el uso compartido pueda volver a empezar por sí solo después de que el teléfono se reinicie y, en Android 14 o versiones posteriores, después de que Haven se actualice. Si no lo haces, el uso compartido seguirá funcionando hasta que el teléfono se reinicie o Haven se actualice, y a partir de entonces quedará detenido hasta que abras Haven.';
  }

  @override
  String get fgsNotificationSharing =>
      'Haven está enviando y recibiendo actualizaciones de ubicación y de los círculos';

  @override
  String get androidResumeNoticeTitle => 'Uso compartido de ubicación detenido';

  @override
  String get androidResumeNoticeBody =>
      'Toca para abrir Haven y reanudar el uso compartido de tu ubicación con tus círculos.';

  @override
  String get androidResumeNoticeChannelName =>
      'Recordatorios de uso compartido';

  @override
  String get fgsNotificationPaused =>
      'Haven está en pausa: abre la app para reanudar el uso compartido';

  @override
  String get fgsNotificationOpen => 'Haven está abierto';

  @override
  String get fgsChannelName => 'Uso compartido de ubicación';

  @override
  String get fgsChannelDescription =>
      'Hace que Haven siga compartiendo tu ubicación cifrada en segundo plano.';

  @override
  String get mapStyleTitle => 'Estilo del mapa';

  @override
  String get mapStyleMinimalTitle => 'Minimalista';

  @override
  String get mapStyleMinimalSubtitle =>
      'Lienzo sereno y de poco detalle que sigue tu tema claro u oscuro';

  @override
  String get mapStyleDetailedTitle => 'Detallado';

  @override
  String get mapStyleDetailedSubtitle =>
      'Calles, etiquetas y lugares a todo color';

  @override
  String get mapStyleOutdoorsTitle => 'Aire libre';

  @override
  String get mapStyleOutdoorsSubtitle =>
      'Terreno sombreado con senderos y parques';

  @override
  String get mapStylePreviewHeader => 'Vista previa';

  @override
  String get mapStylePreviewCity => 'Ciudad';

  @override
  String get mapStylePreviewNature => 'Naturaleza';

  @override
  String mapStylePreviewSemantics(String scene, String style) {
    return 'Vista previa del mapa ($scene): $style';
  }

  @override
  String get aboutTitle => 'Acerca de';

  @override
  String get aboutHeroName => 'Haven';

  @override
  String get aboutHeroTagline =>
      'Compartir ubicación de forma privada y resistente a la censura.';

  @override
  String get aboutLicensesTitle => 'Licencias de código abierto';

  @override
  String get aboutLicensesLegalese => '© 2026 Haven · Licencia MIT';

  @override
  String get aboutReportMapIssue => 'Informar de un problema del mapa';

  @override
  String get aboutSupportOsm => 'Apoyar a OpenStreetMap';

  @override
  String get aboutMapAttribution =>
      '© Stadia Maps · © OpenMapTiles · © OpenStreetMap contributors\nDatos del mapa con licencia ODbL';

  @override
  String get aboutLinkOpenError => 'No se pudo abrir el enlace';

  @override
  String get aboutFooterLicense => 'Con licencia MIT';

  @override
  String aboutFooterVersion(String version) {
    return 'Versión $version';
  }

  @override
  String get relaySettingsBackendCaption =>
      'Haven no tiene servidor propio. Tus actualizaciones cifradas pasan por servidores independientes llamados relés, que no pueden leer tu ubicación ni tus mensajes.';

  @override
  String get commonClearAll => 'Borrar todo';

  @override
  String commonMemberCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: '$countString miembros',
      many: '$countString miembros',
      one: '$countString miembro',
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
  String get circlesTitle => 'Círculos';

  @override
  String get circlesRefreshTooltip => 'Actualizar círculos';

  @override
  String get circlesRequiresIdentity =>
      'Para crear un círculo primero hay que configurar la identidad';

  @override
  String get circlesCreateCta => 'Crear círculo';

  @override
  String get circlesYourCircles => 'Tus círculos';

  @override
  String get circlesEmptyTitle => 'Aún no hay círculos';

  @override
  String get circlesEmptyMessage =>
      'Crea un círculo para empezar a compartir tu ubicación con amigos y familiares de confianza.';

  @override
  String get circlesSheetEmptyMessage =>
      'Crea un círculo para empezar a compartir tu ubicación con contactos de confianza.';

  @override
  String get circlesLoadError => 'No se pudieron cargar los círculos';

  @override
  String get circlesSelectToView =>
      'Selecciona un círculo para ver sus miembros';

  @override
  String get circlesNoMembers => 'No hay miembros en este círculo';

  @override
  String get createCircleTitle => 'Añadir miembros';

  @override
  String createCircleSelectedCount(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'Seleccionados ($countString)';
  }

  @override
  String get createCircleEmptyTitle => 'Añade miembros al círculo';

  @override
  String get createCircleEmptyMessage =>
      'Busca por clave pública o escanea su código QR para añadir miembros.';

  @override
  String get createCircleNoValidMembers =>
      'No hay miembros válidos para invitar';

  @override
  String get createCircleNoIdInQr =>
      'No se encontró ninguna clave pública válida en el código QR';

  @override
  String get memberLookupNotFound =>
      'Todavía no se ha encontrado ninguna cuenta de Haven para esta clave pública. Si esa persona acaba de configurar Haven, vuelve a intentarlo dentro de un minuto.';

  @override
  String get memberLookupIncomplete =>
      'No se pudo terminar de verificar esta clave pública. Comprueba tu conexión e inténtalo de nuevo.';

  @override
  String get createCircleSomethingWentWrong => 'Algo salió mal';

  @override
  String get nameCircleTitle => 'Nombra tu círculo';

  @override
  String nameCircleMembersToInvite(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Se invitará a $countString miembros',
      many: 'Se invitará a $countString miembros',
      one: 'Se invitará a $countString miembro',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleNameLabel => 'Nombre del círculo';

  @override
  String get nameCircleNameHint => 'p. ej., Familia, Amigos cercanos';

  @override
  String get nameCircleNameEmptyError => 'Introduce un nombre para el círculo';

  @override
  String get nameCircleNameTooLongError =>
      'El nombre debe tener 50 caracteres o menos';

  @override
  String get nameCircleSharingInfo =>
      'Todos en este círculo pueden ver la ubicación, el nombre público y la foto de los demás. Tu nombre y tu foto son públicos en la red Nostr, no son privados de este círculo. Este círculo permanece separado de cualquier otro en el que estés, así que sus miembros no pueden ver tus otros círculos ni quién está en ellos.';

  @override
  String get nameCircleCreateCta => 'Crear círculo';

  @override
  String get nameCircleStageCreatingGroup => 'Creando grupo seguro...';

  @override
  String get nameCircleStageComplete => '¡Listo!';

  @override
  String nameCircleProgressSemantics(String stage) {
    return 'Progreso de creación: $stage';
  }

  @override
  String nameCirclePercentComplete(int percent) {
    final intl.NumberFormat percentNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String percentString = percentNumberFormat.format(percent);

    return '$percentString por ciento completado';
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
          'Círculo \"$name\" creado. Invitaciones enviadas hasta ahora: $sentString de $totalString. Haven sigue intentando enviar las demás durante cuatro días como máximo, mientras está abierto y, en segundo plano, cuando tiene permitido reanudar por sí solo el uso compartido. Si para entonces alguien no se ha unido, quita a esa persona y vuelve a añadirla.',
      many:
          'Círculo \"$name\" creado. Invitaciones enviadas hasta ahora: $sentString de $totalString. Haven sigue intentando enviar las demás durante cuatro días como máximo, mientras está abierto y, en segundo plano, cuando tiene permitido reanudar por sí solo el uso compartido. Si para entonces alguien no se ha unido, quita a esa persona y vuelve a añadirla.',
      one:
          'Círculo \"$name\" creado. Invitación enviada hasta ahora: $sentString de 1. Haven sigue intentando enviarla durante cuatro días como máximo, mientras está abierto y, en segundo plano, cuando tiene permitido reanudar por sí solo el uso compartido. Si para entonces la persona invitada no se ha unido, quítala y vuelve a añadirla.',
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
      other:
          '¡Círculo \"$name\" creado! Se enviaron $countString invitaciones.',
      many: '¡Círculo \"$name\" creado! Se enviaron $countString invitaciones.',
      one: '¡Círculo \"$name\" creado! Se envió $countString invitación.',
    );
    return '$_temp0';
  }

  @override
  String get nameCircleIdentityError =>
      'Error de identidad. Comprueba la configuración de tu identidad.';

  @override
  String get nameCircleCreateError =>
      'No se pudo crear el círculo. Inténtalo de nuevo.';

  @override
  String nameCircleRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'Solo puedes estar en $limitString círculos a la vez. Sal de un círculo para poder crear uno nuevo.';
  }

  @override
  String get circleCreateRefusedNoLocationRelay =>
      'Haven no puede crear este círculo: todos los relés que usa para los círculos están, o estuvieron alguna vez, en tus propias listas de relés, así que no puede usar ninguno.';

  @override
  String get circleCreateRefusedCircleFull =>
      'Un círculo nuevo no puede empezar con todas las personas que elegiste. No se ha enviado nada y no se ha creado ningún círculo. Puede que ayude empezar con menos personas.';

  @override
  String get circleCreateRefusedCircleFullOne =>
      'Un círculo nuevo no puede empezar con esta persona. No se ha enviado nada y no se ha creado ningún círculo.';

  @override
  String addMemberTitle(String circleName) {
    return 'Añadir a $circleName';
  }

  @override
  String get addMemberInfo =>
      'En cuanto acepte, verá la ubicación de todos a partir de ese momento, nunca nada de lo enviado antes de que se uniera. También verá las claves públicas de todas las personas que ya están en este círculo.';

  @override
  String get addMemberAlreadyInCircle => 'Ya está en este círculo';

  @override
  String addMemberSendInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Enviar invitaciones',
      many: 'Enviar invitaciones',
      one: 'Enviar invitación',
    );
    return '$_temp0';
  }

  @override
  String addMemberSendingInvitation(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Enviando invitaciones...',
      many: 'Enviando invitaciones...',
      one: 'Enviando invitación...',
    );
    return '$_temp0';
  }

  @override
  String addMemberSentToCircle(int count, String circleName) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Invitaciones enviadas a $circleName',
      many: 'Invitaciones enviadas a $circleName',
      one: 'Invitación enviada a $circleName',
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
          'Invitaciones a $circleName enviadas hasta ahora: $sentString de $totalString. Haven sigue intentando enviar las demás durante cuatro días como máximo, mientras está abierto y, en segundo plano, cuando tiene permitido reanudar por sí solo el uso compartido. Si para entonces alguien no se ha unido, quita a esa persona y vuelve a añadirla.',
      many:
          'Invitaciones a $circleName enviadas hasta ahora: $sentString de $totalString. Haven sigue intentando enviar las demás durante cuatro días como máximo, mientras está abierto y, en segundo plano, cuando tiene permitido reanudar por sí solo el uso compartido. Si para entonces alguien no se ha unido, quita a esa persona y vuelve a añadirla.',
      one:
          'Invitación a $circleName enviada hasta ahora: $sentString de 1. Haven sigue intentando enviarla durante cuatro días como máximo, mientras está abierto y, en segundo plano, cuando tiene permitido reanudar por sí solo el uso compartido. Si para entonces la persona invitada no se ha unido, quítala y vuelve a añadirla.',
    );
    return '$_temp0';
  }

  @override
  String addMemberReinviteNeeded(String circleName) {
    return 'Haven no puede enviar la invitación a $circleName. Quita a esa persona y vuelve a añadirla.';
  }

  @override
  String get memberCannotReceiveInvitations =>
      'Haven no puede invitar a todas las personas que elegiste, porque no ha encontrado adónde enviar al menos una de sus invitaciones. Pide a las personas que elegiste que comprueben que su app puede recibir invitaciones y, después, vuelve a intentarlo.';

  @override
  String get addMemberCircleFull =>
      'Este círculo no tiene espacio para esta persona, así que no se ha añadido a nadie.';

  @override
  String get addMemberCircleFullSeveral =>
      'Este círculo no puede admitir a todas las personas que elegiste, así que no se ha añadido a nadie. Puede que haya espacio para menos personas.';

  @override
  String get missedInvitationsShowWho => 'Ver quién';

  @override
  String missedInvitationsTitle(int count) {
    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Invitaciones no enviadas',
      many: 'Invitaciones no enviadas',
      one: 'Invitación no enviada',
    );
    return '$_temp0';
  }

  @override
  String get addMemberError =>
      'No se pudo añadir al miembro. Inténtalo de nuevo.';

  @override
  String get qrScannerTitle => 'Escanear código QR';

  @override
  String get qrScannerToggleFlash => 'Alternar flash';

  @override
  String get qrScannerSwitchCamera => 'Cambiar de cámara';

  @override
  String get qrScannerInstruction => 'Coloca el código QR dentro del marco';

  @override
  String get qrScannerScanning => 'Escaneando...';

  @override
  String get qrScannerCameraDenied =>
      'Haven necesita acceso a la cámara para escanear un código QR. Puedes permitirlo en Ajustes.';

  @override
  String get qrScannerCameraUnavailable =>
      'La cámara no está disponible en este momento.';

  @override
  String get circleMemberNoRecentLocation => 'Sin ubicación reciente';

  @override
  String get circleMemberRemoveTooltip => 'Quitar del círculo';

  @override
  String circleMemberRemoveDialogTitle(String name) {
    return '¿Quitar a $name?';
  }

  @override
  String get circleMemberRemoveDialogBody =>
      'Esa persona deja de poder leer nada nuevo de este círculo en cuanto el resto del círculo se pone al día. Eso suele tardar unos minutos, y más si alguien estaba sin conexión en ese momento. Lo que ya recibió se queda en su teléfono. Para deshacerlo, tendrías que enviarle una invitación nueva.';

  @override
  String get circleMemberRemoveConfirm => 'Quitar';

  @override
  String circleMemberRemoveInProgress(String name) {
    return 'Quitando a $name…';
  }

  @override
  String circleMemberRemoveSuccess(String name) {
    return 'Se ha quitado a $name del círculo';
  }

  @override
  String circleMemberRemoveError(String name) {
    return 'No se pudo quitar a $name. No ha cambiado nada: comprueba tu conexión e inténtalo de nuevo.';
  }

  @override
  String circleMemberRemoveAwaitingAnnouncement(String name) {
    return 'Todavía se está quitando a $name: a la espera de los relés. Hasta que se complete, no se comparte nada con este círculo.';
  }

  @override
  String get circleMemberAdmin => 'Administrador';

  @override
  String get circleMemberHintNoLocation => 'sin ubicación disponible';

  @override
  String get circleMemberHintMember => 'miembro';

  @override
  String get circleMemberHintTapToCenter =>
      'toca para centrar el mapa en su ubicación';

  @override
  String get pendingMemberRetryTooltip => 'Reintentar validación';

  @override
  String get pendingMemberRemoveTooltip => 'Quitar de la lista';

  @override
  String get pendingMemberValidating => 'Validando';

  @override
  String get pendingMemberValid => 'Válido';

  @override
  String get pendingMemberWarning => 'Advertencia';

  @override
  String get pendingMemberCheckingAvailability =>
      'Comprobando disponibilidad...';

  @override
  String get pendingMemberReadyToInvite => 'Listo para invitar';

  @override
  String get pendingMemberNeedsUpdate => 'Necesita actualizar o abrir Haven';

  @override
  String get memberKeyPackageStale =>
      'Haven no puede invitar a esta persona ahora mismo. Pídele que abra Haven y vuelve a intentarlo.';

  @override
  String get memberSearchHint => 'Introduce la clave pública...';

  @override
  String get memberSearchPasteTooltip => 'Pegar desde el portapapeles';

  @override
  String get memberSearchAddTooltip => 'Añadir miembro';

  @override
  String get memberSearchScanTooltip => 'Escanear código QR';

  @override
  String get memberSearchHelper =>
      'Pide a tus contactos su clave pública o código QR';

  @override
  String get memberSearchNoValidId =>
      'No se encontró ninguna clave pública válida';

  @override
  String get memberSearchAlreadyAdded => 'Ya está en la lista';

  @override
  String get memberPickerSectionRoster => 'Miembros de tus círculos';

  @override
  String get memberPickerTierRoster => 'Miembro de tus círculos';

  @override
  String get memberPickerNoMatches => 'No hay coincidencias en tus círculos';

  @override
  String get memberPickerLoading =>
      'Cargando la lista de personas de tus círculos';

  @override
  String get memberPickerDirectoryUnavailable =>
      'En este momento no se pudo cargar la lista de personas de tus círculos';

  @override
  String memberPickerMatchesAnnouncement(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'Coincidencias: $countString';
  }

  @override
  String get memberPickerReasonSelf => 'Esta es tu propia clave pública';

  @override
  String get memberPickerReadPublicKey => 'Leer clave pública en voz alta';

  @override
  String get memberPickerSectionRecent => 'Recientemente en tus círculos';

  @override
  String get memberPickerTierRecent => 'Recientemente en tus círculos';

  @override
  String get memberPickerNicknameNote =>
      'Tu apodo para esta persona, no su nombre público';

  @override
  String memberPickerCollisionCircleLabel(String circleName) {
    return 'Círculo: $circleName';
  }

  @override
  String get memberPickerStrangerLookingUp => 'Buscando el perfil publicado…';

  @override
  String get memberPickerStrangerNotFound =>
      'No se encontró ningún nombre publicado';

  @override
  String memberPickerStrangerFoundAnnouncement(String name) {
    return 'Nombre publicado: $name';
  }

  @override
  String selectedMembersMore(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return '+$countString más';
  }

  @override
  String get invitationCardHeading => 'Invitación a un círculo';

  @override
  String invitationCardSemantics(String inviter) {
    return 'Invitación para unirte a un círculo, enviada por $inviter';
  }

  @override
  String invitationCardInvitedBySemantics(String inviter) {
    return 'Invitación enviada por la clave pública $inviter';
  }

  @override
  String invitationCardInvitedBy(String inviter) {
    return 'Invitación de: $inviter';
  }

  @override
  String get invitationCardNicknameNote =>
      'Tu apodo para esta persona, no su nombre público';

  @override
  String get invitationCardJustNow => 'Ahora mismo';

  @override
  String invitationCardDaysAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'hace ${countString}d';
  }

  @override
  String invitationCardHoursAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'hace ${countString}h';
  }

  @override
  String invitationCardMinutesAgo(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    return 'hace ${countString}m';
  }

  @override
  String get invitationCardDecline => 'Rechazar';

  @override
  String get invitationCardAccept => 'Aceptar';

  @override
  String get invitationAcceptedSnack => 'Invitación aceptada';

  @override
  String get invitationDeclinedSnack => 'Invitación rechazada';

  @override
  String get invitationAcceptError =>
      'No se pudo aceptar la invitación. Inténtalo de nuevo.';

  @override
  String invitationNeedsNewInviteError(String name) {
    return 'Esta invitación ya no se puede usar. Pide a $name que te invite de nuevo. Puede que primero tenga que actualizar Haven.';
  }

  @override
  String get rejoinDialogTitle => '¿Volver a unirte a este círculo?';

  @override
  String rejoinDialogBody(String inviterName, String circleName) {
    return '$inviterName te ha invitado a «$circleName», que ya está en este teléfono. Puede pasar si te quitaron del círculo y te volvieron a invitar. Si vuelves a unirte, se reemplazará la copia del círculo que hay en este teléfono. Rechazar pone fin a esta invitación para siempre; Cancelar la conserva para más adelante.';
  }

  @override
  String rejoinDialogBodyUnnamed(String circleName) {
    return 'Te han invitado a «$circleName», que ya está en este teléfono. Puede pasar si te quitaron del círculo y te volvieron a invitar. Si vuelves a unirte, se reemplazará la copia del círculo que hay en este teléfono. Rechazar pone fin a esta invitación para siempre; Cancelar la conserva para más adelante.';
  }

  @override
  String get rejoinDialogConfirm => 'Volver a unirme';

  @override
  String invitationRosterFullError(int limit) {
    final intl.NumberFormat limitNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String limitString = limitNumberFormat.format(limit);

    return 'Solo puedes estar en $limitString círculos a la vez. Sal de un círculo y luego podrás aceptar esta invitación.';
  }

  @override
  String get invitationOwnChangeUnresolvedError =>
      'Esta invitación aún no se puede aceptar. Un cambio que hizo este teléfono en el círculo sigue esperando a que un relé lo confirme. Tu invitación se conserva. Puedes aceptarla más adelante.';

  @override
  String get invitationDeclineError =>
      'No se pudo rechazar la invitación. Inténtalo de nuevo.';

  @override
  String get circleSelectorLabel => 'Selector de círculo';

  @override
  String get circleSelectorPlaceholder => 'Selecciona un círculo';

  @override
  String get circleSelectorNewCircle => 'Nuevo círculo';

  @override
  String get circleSelectorLoadError => 'No se pudieron cargar los círculos';

  @override
  String get circleSelectorStillLoading => 'Aún cargando…';

  @override
  String get circleSelectorExpandedAnnouncement =>
      'Lista de círculos expandida';

  @override
  String get circleSelectorCollapsedAnnouncement =>
      'Lista de círculos contraída';

  @override
  String get circleDetailsButtonTooltip => 'Detalles del círculo';

  @override
  String get circleDetailsTitle => 'Detalles del círculo';

  @override
  String circleDetailsMembersWithEpoch(String members, int epoch) {
    final intl.NumberFormat epochNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String epochString = epochNumberFormat.format(epoch);

    return '$members · época $epochString';
  }

  @override
  String circleDetailsMetaWithExpiry(String meta, String expiry) {
    return '$meta · caducidad $expiry';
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
      many: '$countString min',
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
      other: '$countString s',
      many: '$countString s',
      one: '$countString s',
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
      other: 'aproximadamente $countString minutos',
      many: 'aproximadamente $countString minutos',
      one: 'aproximadamente $countString minuto',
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
      other: '$countString segundos',
      many: '$countString segundos',
      one: '$countString segundo',
    );
    return '$_temp0';
  }

  @override
  String circleDetailsExpirySemantics(String meta, String expiry) {
    return '$meta. Haven pide a los relés que, al cabo de $expiry, descarten las actualizaciones de ubicación que envías a este círculo.';
  }

  @override
  String get circleDetailsRelaysHeading => 'Relés de este círculo';

  @override
  String get circleDetailsNoRelays => '(ninguno registrado)';

  @override
  String get circleDetailsRelaysNote =>
      'Las actualizaciones cifradas de este círculo viajan por estos relés. Se fijaron al crear el círculo y aún no se pueden cambiar en Haven; los cambios en tu lista de relés no los afectan.';

  @override
  String get circleDetailsAddMember => 'Añadir miembro';

  @override
  String get circleDetailsLeaveCircle => 'Salir del círculo';

  @override
  String get circleDetailsLeavingInProgress => 'Saliendo del círculo…';

  @override
  String get leaveCircleDialogTitle => 'Salir del círculo';

  @override
  String get leaveCircleDialogBody =>
      '¿Salir de este círculo? Dejarás de enviar tu ubicación a sus miembros y de ver la suya. La última ubicación que enviaste se queda en sus teléfonos durante un día como máximo. Esto no se puede deshacer: necesitarías una invitación nueva para volver.';

  @override
  String get leaveDisbandedCircleDialogBody =>
      'Este círculo ha terminado, así que ya no se comparte nada con él. Salir del círculo lo quita de este teléfono.';

  @override
  String get leaveRemovedCircleDialogBody =>
      'Ya no estás en este círculo, así que no se comparte nada con él. Salir del círculo lo quita de este teléfono.';

  @override
  String get leaveCircleDialogAdminNote =>
      'Tienes el rol de Administrador en este círculo. Antes de que salgas, Haven intenta dar ese rol a otra persona del círculo para que el círculo pueda seguir funcionando.';

  @override
  String get leaveCircleConfirm => 'Salir';

  @override
  String get leaveCircleIdentityUnavailable => 'Identidad no disponible';

  @override
  String get leaveCircleSuccess => 'Saliste del círculo correctamente';

  @override
  String get leaveCircleError => 'No se pudo salir del círculo';

  @override
  String get legacyCircleRecreateCta => 'Volver a crear círculo';

  @override
  String get storageResetTitle => 'Haven se ha actualizado';

  @override
  String get storageResetKept =>
      'Tu identidad no ha cambiado, y el perfil público que ya publicaste sigue igual.';

  @override
  String get storageResetLost =>
      'Para pasar al nuevo motor de cifrado de Haven, se eliminaron los círculos creados antes de esta actualización. Vuelve a crearlos e invita de nuevo a sus miembros. También se eliminaron los apodos que pusiste a otras personas antes de esta actualización y cualquier cambio de perfil que para entonces no se hubiera terminado de guardar.';

  @override
  String get storageResetRelays =>
      'Esta actualización restableció tus ajustes de relés a los valores predeterminados de Haven. No se publicarán hasta que continúes o vuelvas de Ajustes de relés, así que puedes añadir primero tus propios relés.';

  @override
  String get storageResetContinue => 'Continuar';

  @override
  String get storageResetOpenRelaySettings => 'Ajustes de relés';

  @override
  String get storageResetAcknowledgeFailed =>
      'Haven no pudo guardar tu respuesta. Hasta que se guarde, Haven no publicará tus ajustes de relés ni tu clave de invitación, así que nadie puede invitarte todavía. Vuelve a intentarlo o Haven te lo volverá a preguntar la próxima vez que se abra.';

  @override
  String get circlesPanelCollapsedAnnouncement => 'Panel de círculos contraído';

  @override
  String get circlesPanelExpandedAnnouncement => 'Panel de círculos expandido';

  @override
  String get circlesPanelSlightlyOpenAnnouncement =>
      'Panel de círculos ligeramente abierto';

  @override
  String get circlesPanelHalfOpenAnnouncement =>
      'Panel de círculos abierto a la mitad';

  @override
  String get circleMemberAnnouncementSelf => 'tú';

  @override
  String get circleMemberAnnouncementFallback => 'miembro';

  @override
  String get invitationsRefreshTooltip => 'Actualizar invitaciones';

  @override
  String get invitationsLoadError => 'No se pudieron cargar las invitaciones';

  @override
  String invitationsNoticeRefused(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          '$countString relés de bandeja de entrada no permitieron que Haven leyera tus invitaciones, así que una invitación enviada solo a esos relés no te llegará. En Ajustes de relés, quítalos o añade otro relé.',
      many:
          '$countString relés de bandeja de entrada no permitieron que Haven leyera tus invitaciones, así que una invitación enviada solo a esos relés no te llegará. En Ajustes de relés, quítalos o añade otro relé.',
      one:
          'Un relé de bandeja de entrada no permitió que Haven leyera tus invitaciones, así que una invitación enviada solo a ese relé no te llegará. En Ajustes de relés, quítalo o añade otro relé.',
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
          'Llegaron $countString invitaciones, pero no se pudieron guardar en este dispositivo.',
      many:
          'Llegaron $countString invitaciones, pero no se pudieron guardar en este dispositivo.',
      one: 'Llegó una invitación, pero no se pudo guardar en este dispositivo.',
    );
    return '$_temp0';
  }

  @override
  String get invitationsNoticeOffline =>
      'Haven no pudo conectar con tus relés de bandeja de entrada, así que las invitaciones nuevas todavía no pueden aparecer.';

  @override
  String get invitationsNoticeIncomplete =>
      'Haven no pudo terminar de comprobar todos tus relés de bandeja de entrada, así que puede que algunas invitaciones todavía no aparezcan.';

  @override
  String get invitationsNoticeOpenRelaySettings => 'Ajustes de relés';

  @override
  String get invitationsEmptyTitle => 'Sin invitaciones';

  @override
  String get invitationsEmptyMessage =>
      'Cuando alguien te invite a un círculo, aparecerá aquí.';

  @override
  String get refreshRingSemanticNoInbox =>
      'No hay bandeja de entrada configurada, abre los ajustes de relés';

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
      other: '$checkedString de $totalString relés comprobados',
      many: '$checkedString de $totalString relés comprobados',
      one: '$checkedString de 1 relé comprobado',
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
      other: 'Invitaciones comprobadas en todos los $totalString relés',
      many: 'Invitaciones comprobadas en todos los $totalString relés',
      one: 'Invitaciones comprobadas en el relé',
    );
    return '$_temp0';
  }

  @override
  String get refreshRingSemanticInboxNone =>
      'No se pudieron comprobar las invitaciones en ningún relé';

  @override
  String refreshRingSemanticInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Invitaciones comprobadas en $okString de $totalString relés';
  }

  @override
  String get refreshRingAnnouncementChecking => 'Comprobando relés';

  @override
  String get refreshRingAnnouncementInboxAll =>
      'Invitaciones comprobadas en todos los relés';

  @override
  String refreshRingAnnouncementInboxPartial(int ok, int total) {
    final intl.NumberFormat okNumberFormat = intl.NumberFormat.decimalPattern(
      localeName,
    );
    final String okString = okNumberFormat.format(ok);
    final intl.NumberFormat totalNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String totalString = totalNumberFormat.format(total);

    return 'Invitaciones comprobadas en $okString de $totalString relés';
  }

  @override
  String get refreshRingAnnouncementInboxNone =>
      'No se pudieron comprobar las invitaciones en ningún relé';

  @override
  String get refreshRingAnnouncementNoInbox =>
      'No hay bandeja de entrada configurada';

  @override
  String get identityTitle => 'Identidad';

  @override
  String get identityLoadError =>
      'Algo salió mal al cargar tu identidad. Inténtalo de nuevo.';

  @override
  String get identityMissingTitle => 'Sin identidad';

  @override
  String get identityMissingMessage =>
      'Tu identidad ha desaparecido. Configura una nueva para seguir usando Haven.';

  @override
  String get identitySetUpCta => 'Configurar identidad';

  @override
  String get identityUnreadableTitle => 'Identidad aún no disponible';

  @override
  String get identityUnreadableMessage =>
      'Haven no puede leer tu identidad en este teléfono ahora mismo. Eso no significa que haya desaparecido: Haven lo sigue intentando y la mostrará aquí en cuanto se pueda leer.';

  @override
  String get identityPublicKeyQrTitle => 'QR de la clave pública';

  @override
  String get identityPublicKeyQrSubtitle =>
      'Cómo te invitan otros a sus círculos';

  @override
  String get identityAdvancedTitle => 'Avanzado';

  @override
  String get identityAdvancedSubtitle =>
      'Clave pública, clave secreta, eliminar';

  @override
  String get profileIsPublicNoticeTitle => 'Tu perfil es público';

  @override
  String get profileIsPublicNoticeBody =>
      'Tu nombre visible y tu foto son visibles para cualquiera en la red Nostr, no solo para los miembros de tus círculos. Comparte solo lo que no te importe hacer público.';

  @override
  String get identityAdvancedExportError =>
      'No se pudo exportar la clave secreta. Inténtalo de nuevo.';

  @override
  String get identityAdvancedDeleteTitle => '¿Eliminar la identidad?';

  @override
  String get identityAdvancedDeleteBody =>
      'Esto elimina tu identidad y todos los datos de tus círculos de este teléfono. Todo lo que ya se haya publicado con ella se queda donde está: tu nombre y tus claves en los relés que los tengan, y tu foto en los servicios de alojamiento de imágenes a los que se haya subido. Asegúrate de haber respaldado tu clave secreta si quieres poder recuperar esa identidad.';

  @override
  String get identityAdvancedDeleteConfirm => 'Eliminar';

  @override
  String get identityAdvancedDeletedSnack => 'Identidad eliminada';

  @override
  String get identityAdvancedDeleteError =>
      'No se pudo eliminar la identidad. Inténtalo de nuevo.';

  @override
  String get identityAdvancedDeletingProgress => 'Eliminando tu identidad…';

  @override
  String identityAdvancedCopiedToClipboard(String label) {
    return '$label copiado al portapapeles';
  }

  @override
  String get identityAdvancedSecretCopiedWarning =>
      'Clave secreta copiada. Advertencia: otras apps pueden leer tu portapapeles. Pégala en un lugar seguro y borra tu portapapeles.';

  @override
  String get identityAdvancedMissingBody =>
      'No hay ninguna identidad configurada.';

  @override
  String get identityAdvancedPublicKeyLabel => 'Clave pública';

  @override
  String get identityAdvancedPublicKeyHexLabel => 'Clave pública (hex)';

  @override
  String get identityAdvancedCopyValue => 'Clave pública';

  @override
  String get identityAdvancedCopyPublicKeyTooltip => 'Copiar clave pública';

  @override
  String get identityAdvancedCopyHexTooltip => 'Copiar hex';

  @override
  String get identityAdvancedSecretKeyTitle => 'Clave secreta';

  @override
  String get identityAdvancedSecretKeyWarning =>
      'Tu clave secreta da acceso total a tu identidad. No la compartas nunca con nadie.';

  @override
  String get identityAdvancedRevealSecretKey => 'Mostrar clave secreta';

  @override
  String get identityAdvancedHideSecretKey => 'Ocultar clave secreta';

  @override
  String get identityAdvancedCopySecretKeyTooltip => 'Copiar clave secreta';

  @override
  String get identityAdvancedDeleteIdentityCta => 'Eliminar identidad';

  @override
  String get qrCodeLoadError =>
      'Algo salió mal al cargar tu clave pública. Inténtalo de nuevo.';

  @override
  String get qrCodeYourPublicKeyLabel => 'Tu clave pública';

  @override
  String get qrCodeWhatIsThisTitle => '¿Qué es esto?';

  @override
  String get qrCodeExplainerKeys =>
      'Haven funciona sobre Nostr, una red abierta sin ninguna cuenta de empresa ni registro detrás. Tu identidad no es más que un par de claves: una clave secreta que solo tú posees, y esta clave pública generada a partir de ella.';

  @override
  String get qrCodeExplainerUsername =>
      'Tu clave pública funciona como un nombre de usuario que es seguro compartir. Las personas escanean este código, o pegan tu clave pública, para invitarte a un círculo. Compartirla no puede revelar dónde estás. Tu nombre visible y tu foto ya son públicos, así que esto no añade nada.';

  @override
  String get displayNameCardTitle => 'Nombre visible';

  @override
  String get displayNameCardLoadError =>
      'No se pudo cargar tu nombre visible. Inténtalo más tarde.';

  @override
  String get displayNameCardHint => 'Introduce tu nombre visible';

  @override
  String get displayNameCardSavedLabel => 'Nombre visible guardado';

  @override
  String get displayNameCardSaveLabel => 'Guardar nombre visible';

  @override
  String get displayNameCardSavingLabel => 'Guardando nombre visible';

  @override
  String get displayNameCardRetryLabel => 'Error al guardar. Reintentar';

  @override
  String get displayNameCardSavedAnnouncement => 'Nombre visible guardado';

  @override
  String get displayNameCardSaveFailedAnnouncement =>
      'Error al guardar, inténtalo de nuevo';

  @override
  String get npubQrCopiedSnack => 'Clave pública copiada al portapapeles';

  @override
  String get npubQrCopyButton => 'Copiar clave pública';

  @override
  String get circleMemberPublicKeyCopied =>
      'Clave pública copiada al portapapeles';

  @override
  String get circleMemberCopyPublicKeyHint => 'Copiar clave pública';

  @override
  String get circleMemberSetNicknameMenuItem => 'Poner apodo';

  @override
  String get circleMemberCopyPublicKeyMenuItem => 'Copiar clave pública';

  @override
  String get memberProfileRefreshErrorGeneric =>
      'No se pudieron actualizar los perfiles. Inténtalo de nuevo.';

  @override
  String get memberDetailSheetTitle => 'Detalles del miembro';

  @override
  String get memberNicknameSheetHint => 'Introduce un apodo';

  @override
  String get memberNicknameSheetLabel => 'Apodo';

  @override
  String get memberNicknameSheetSave => 'Guardar apodo';

  @override
  String get memberNicknameSheetClear => 'Borrar apodo';

  @override
  String get memberNicknameSheetSavedAnnouncement => 'Apodo guardado';

  @override
  String get memberNicknameSheetClearedAnnouncement => 'Apodo borrado';

  @override
  String get memberNicknameSheetSavedLabel => 'Apodo guardado';

  @override
  String get memberNicknameSheetNoneLabel => 'Sin apodo';

  @override
  String get memberNicknameSheetSavingLabel => 'Guardando apodo';

  @override
  String get memberNicknameSheetRetryLabel =>
      'No se guardó el apodo. Reintentar';

  @override
  String get memberNicknameSheetSaveFailedAnnouncement =>
      'No se guardó el apodo, inténtalo de nuevo';

  @override
  String get npubQrScanLabel => 'Escanéame para añadirme';

  @override
  String get npubQrSemanticsLabel => 'Código QR de tu clave pública';

  @override
  String get photoHeaderRemoveTitle => '¿Quitar la foto de perfil?';

  @override
  String get photoHeaderRemoveBody =>
      'Esto quita tu foto de tu perfil público. El archivo de imagen sigue en los servidores a los que se haya subido, y las copias que otras personas ya hayan descargado se quedan con ellas.';

  @override
  String get photoHeaderEditPhoto => 'Editar foto';

  @override
  String get photoHeaderRemove => 'Quitar';

  @override
  String get photoHeaderViewPhotoSemantics => 'Ver foto de perfil';

  @override
  String get photoHeaderAddPhotoSemantics => 'Añadir foto de perfil';

  @override
  String get photoHeaderChangePhotoSemantics => 'Cambiar foto de perfil';

  @override
  String get avatarPickerPhotoUpdatedAnnouncement => 'Foto actualizada.';

  @override
  String get avatarPickerPhotoRemoved => 'Foto quitada.';

  @override
  String get avatarPickerRemoveError =>
      'No se pudo quitar tu foto. Inténtalo de nuevo.';

  @override
  String get avatarPickerUpdateError =>
      'No se pudo actualizar tu foto. Inténtalo de nuevo.';

  @override
  String get avatarPickerCropTitle => 'Recortar foto';

  @override
  String get avatarPickerCropDone => 'Listo';

  @override
  String get avatarPickerCropCancel => 'Cancelar';

  @override
  String get avatarFullscreenClose => 'Cerrar';

  @override
  String get avatarFullscreenSemantics => 'Foto de perfil, pantalla completa';

  @override
  String get avatarFullscreenLoadError => 'No se pudo cargar la foto';

  @override
  String get mapLocationOffMessage =>
      'Activa la ubicación para verte a ti y a tus círculos en el mapa.';

  @override
  String get mapGettingLocation => 'Obteniendo ubicación...';

  @override
  String get mapLocationOffTitle => 'La ubicación está desactivada';

  @override
  String get mapLocationErrorTitle => 'Error de ubicación';

  @override
  String get mapLocationUnavailable => 'Ubicación temporalmente no disponible';

  @override
  String get mapLocationNoPermissionTitle => 'Haven no puede usar tu ubicación';

  @override
  String get mapLocationSharingStoppedServiceOff =>
      'La ubicación está desactivada en este dispositivo, así que Haven ha dejado de compartir tu ubicación con tus círculos. Actívala para volver a compartirla.';

  @override
  String get mapLocationSharingStoppedPermission =>
      'Haven ya no tiene permiso para usar tu ubicación, así que el uso compartido se ha detenido. Permite el acceso a la ubicación para reanudarlo.';

  @override
  String get mapLocationSharingStoppedPermissionSettings =>
      'El permiso de ubicación de Haven está desactivado en los ajustes del sistema, así que el uso compartido se ha detenido. Actívalo ahí para reanudarlo.';

  @override
  String get mapLocationSharingStoppedBoth =>
      'Haven ha dejado de compartir tu ubicación. Activa la ubicación de este dispositivo y permite que Haven la use.';

  @override
  String get mapLocationSharingStoppedUnknown =>
      'Haven ha dejado de recibir tu ubicación, así que el uso compartido se ha detenido. Comprueba que la ubicación está activada y que Haven tiene permiso para usarla.';

  @override
  String get mapLocationAccessRestoredAnnouncement =>
      'Haven vuelve a tener acceso a tu ubicación. El uso compartido se ha reanudado.';

  @override
  String get clockSkewTitle => 'El reloj de este teléfono no está en hora';

  @override
  String get clockSkewBodyRejected =>
      'Hay relés que rechazan la hora que este teléfono pone en lo que Haven envía, así que puede que tu ubicación no llegue a tus círculos y puede que otras personas no puedan invitarte. Activa la fecha y la hora automáticas en los ajustes del sistema para solucionarlo.';

  @override
  String get clockSkewBodyBehind =>
      'Este teléfono va atrasado respecto a los demás miembros de tus círculos: tus ubicaciones se envían, pero caducan antes de tiempo y tus círculos pueden perderse algunas o todas. Activa la fecha y la hora automáticas en los ajustes del sistema para solucionarlo.';

  @override
  String get clockSkewResolvedAnnouncement =>
      'El problema del reloj ha desaparecido.';

  @override
  String get clockSkewTitleDisagreement =>
      'Algún reloj de uno de tus círculos no está en hora';

  @override
  String get clockSkewBodyDisagreement =>
      'El reloj de este teléfono y el de otro miembro no coinciden: hay dos minutos o más de diferencia entre ellos. Si el que no está en hora es el de este teléfono, tus ubicaciones pueden caducar antes de que nadie las vea. Activa la fecha y la hora automáticas en los ajustes del sistema para descartar el de este teléfono.';

  @override
  String get clockSkewDisagreementResolvedAnnouncement =>
      'El aviso del reloj ha desaparecido.';

  @override
  String get sharingHealthTitleStopped =>
      'El uso compartido de ubicación se ha detenido';

  @override
  String get sharingHealthTitleNotSending =>
      'Tu ubicación no se está compartiendo';

  @override
  String get sharingHealthTitleNotReceiving =>
      'No estás recibiendo ubicaciones';

  @override
  String sharingHealthNoUpdatesMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other:
          'Sin actualizaciones desde hace aproximadamente $countString minutos',
      many:
          'Sin actualizaciones desde hace aproximadamente $countString minutos',
      one: 'Sin actualizaciones desde hace aproximadamente $countString minuto',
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
      other:
          'Sin actualizaciones desde hace aproximadamente $countString horas',
      many: 'Sin actualizaciones desde hace aproximadamente $countString horas',
      one: 'Sin actualizaciones desde hace aproximadamente $countString hora',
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
      other: 'Sin actualizaciones desde hace aproximadamente $countString días',
      many: 'Sin actualizaciones desde hace aproximadamente $countString días',
      one: 'Sin actualizaciones desde hace aproximadamente $countString día',
    );
    return '$_temp0';
  }

  @override
  String get sharingHealthRepairAction => 'Reparar';

  @override
  String get sharingHealthRepairScheduled =>
      'Haven reparará este círculo cuando no esté llegando ningún otro cambio del círculo. Los demás se pondrán al día cuando sus teléfonos hayan recibido la reparación.';

  @override
  String get sharingHealthRepairNothingToDo =>
      'Ahora mismo no hay nada que reparar. Haven lo seguirá intentando.';

  @override
  String get sharingHealthRepairUnresolvedAnnouncement =>
      'El uso compartido de ubicación sigue sin funcionar.';

  @override
  String get sharingHealthResumedAnnouncement =>
      'El uso compartido de ubicación vuelve a funcionar.';

  @override
  String get sharingHealthTitleQuarantined =>
      'Haven no puede abrir este círculo ahora mismo';

  @override
  String get sharingHealthBodyQuarantined =>
      'Algo salió mal al cargar este círculo en este teléfono. El círculo sigue aquí.';

  @override
  String get sharingHealthTitleDisbanded => 'Este círculo ha terminado';

  @override
  String get sharingHealthBodyDisbanded =>
      'Una persona con el rol de Administrador puso fin a este círculo, así que ya no se comparte nada con él. Sal del círculo para quitarlo de este teléfono.';

  @override
  String get sharingHealthTitleRemoved => 'Ya no estás en este círculo';

  @override
  String get sharingHealthBodyRemoved =>
      'Ya no se comparte nada con este círculo. Si te invitan de nuevo, al aceptar la invitación recuperarás el círculo. Sal del círculo para quitarlo de este teléfono.';

  @override
  String get sharingHealthQuarantineRetryHint =>
      'Haven vuelve a intentar cargar este círculo';

  @override
  String get sharingHealthQuarantineRetryFailedAnnouncement =>
      'Haven sigue sin poder abrir este círculo.';

  @override
  String get sharingHealthTitleUnrecoverable =>
      'Este círculo ha dejado de funcionar en este teléfono';

  @override
  String get sharingHealthBodyUnrecoverable =>
      'Haven ya no puede enviar ni recibir actualizaciones en este círculo desde este teléfono. Pide a alguna de las personas con el rol de Administrador del círculo que te quite y te vuelva a añadir. Si nadie puede, crea un círculo nuevo con las mismas personas.';

  @override
  String get sharingHealthTitleStalled =>
      'Haven no puede leer las actualizaciones de este círculo';

  @override
  String get sharingHealthBodyStalled =>
      'Parece que este teléfono se perdió un cambio en el círculo y no pudo encontrarlo en los relés. Pide a alguna de las personas con el rol de Administrador del círculo que te quite y te vuelva a añadir. Si nadie puede, crea un círculo nuevo con las mismas personas.';

  @override
  String get sharingHealthTitlePaused => 'Haven ha pausado este círculo';

  @override
  String get sharingHealthBodyCollision =>
      'Haven ha encontrado un problema con este círculo en este teléfono y ha dejado de compartir con él para mantener tu ubicación privada. Salir del círculo es la única forma de solucionarlo. Para volver a unirte, necesitarás una invitación nueva.';

  @override
  String get sharingHealthBodyCannotCheck =>
      'Haven no ha podido comprobar este círculo en este teléfono, así que ha pausado el uso compartido con él para mantener tu ubicación privada. Volverá a comprobarlo por sí solo.';

  @override
  String get sharingHealthTitleLeaving => 'Estás saliendo de este círculo';

  @override
  String get sharingHealthBodyLeaving =>
      'No se comparte nada con este círculo mientras Haven termina de salir de él. Esto puede tardar aproximadamente un día. Cuando termine, el círculo desaparecerá de este teléfono.';

  @override
  String get sharingHealthBodyRemovalUnmade =>
      'Una eliminación que pediste no se llegó a hacer, así que Haven ha pausado el envío de tu ubicación a este círculo para que no la vea ninguna persona que intentaste quitar.';

  @override
  String get sharingHealthBodyRemovalUnmadeNoNotice =>
      'Una eliminación que pediste no se llegó a hacer, así que Haven ha pausado el envío de tu ubicación a este círculo para que no la vea ninguna persona que intentaste quitar. Abre la lista de miembros para ver quién sigue en el círculo.';

  @override
  String get sharingHealthBodyDepartureDue =>
      'Alguien ha salido de este círculo y su salida aún no se ha completado. Hasta que se complete, Haven no comparte tu ubicación con este círculo.';

  @override
  String get sharingHealthTitleBackgroundPaused =>
      'El uso compartido en segundo plano está en pausa para este círculo';

  @override
  String get sharingHealthBodyAwaitsForeground =>
      'Los relés de este círculo cambiaron mientras Haven estaba en segundo plano. Haven termina de hacer el cambio mientras está abierto, o en segundo plano cuando tiene permitido reanudar por sí solo el uso compartido. Hasta entonces, en segundo plano no se comparte nada con este círculo.';

  @override
  String get sharingHealthBodyAwaitingRelays =>
      'Un cambio en este círculo está esperando a que un relé lo confirme. Hasta entonces, Haven no envía tu ubicación a este círculo ni muestra ubicaciones nuevas de él. Haven sigue intentándolo mientras está abierto y, en segundo plano, cuando tiene permitido reanudar por sí solo el uso compartido.';

  @override
  String get sharingHealthTitleRelaysRequireAuth =>
      'Los relés de este círculo no aceptan los mensajes de Haven';

  @override
  String get sharingHealthBodyRelaysRequireAuth =>
      'Los relés de este círculo solo aceptan mensajes de apps que se identifican ante ellos. Haven no se identifica para enviar los mensajes de los círculos, porque eso mostraría a los relés quién envía esos mensajes. Por eso, tu ubicación y tus cambios no pueden llegar a este círculo. Para seguir compartiendo con estas personas, crea un círculo nuevo.';

  @override
  String get sharingHealthBodyAcknowledged =>
      'Un relé ha aceptado un cambio en este círculo y Haven lo está terminando. Hasta que termine, las actualizaciones de este círculo quedan en espera.';

  @override
  String get sharingHealthBodyStagedWithoutRecord =>
      'No se ha podido guardar un cambio en este círculo, así que no se ha enviado. Haven lo resuelve, como muy tarde, la próxima vez que se inicie; hasta entonces, las actualizaciones de este círculo quedan en espera.';

  @override
  String get sharingHealthBodyStoredInput =>
      'Este teléfono tiene actualizaciones de este círculo que aún no ha podido procesar. Hasta que lo haga, Haven no comparte tu ubicación con este círculo.';

  @override
  String get sharingHealthBodySessionHeld =>
      'Haven todavía está cerrando su última conexión, así que el uso compartido de ubicación está en pausa. Se reanudará en cuanto termine. Reiniciar tu teléfono siempre lo resuelve.';

  @override
  String get sharingHealthRepairHintAnyMember =>
      'Haven vuelve a conectar con los relés, reintenta enviar tu ubicación y puede darle a este círculo claves de cifrado nuevas';

  @override
  String get sharingHealthAttentionAnnouncement =>
      'El uso compartido de ubicación necesita atención en este círculo. Abre Detalles del círculo para ver por qué.';

  @override
  String changeNoticeArrivedAnnouncement(String circleName) {
    return 'Algo sobre los cambios recientes en $circleName requiere tu atención. Abre los detalles de ese círculo para leerlo.';
  }

  @override
  String get circleDetailsAttentionTooltip =>
      'Detalles del círculo, necesita atención';

  @override
  String circleRowAttentionSemantics(String circleName) {
    return '$circleName, necesita atención';
  }

  @override
  String get changeNoticeHeading => 'Cambios en este círculo';

  @override
  String get changeNoteRemovalUndone =>
      'Un cambio en este círculo no se llegó a aplicar. Si quitaba a alguien, cualquier persona que quitara sigue en el círculo y puede ver lo que se comparte en él.';

  @override
  String get changeNoteChangeUndone =>
      'Un cambio en este círculo no se llegó a aplicar, así que no ha cambiado nada. Si era tuyo y aún lo quieres, vuelve a hacerlo.';

  @override
  String get changeNoteMayBeOutOfStep =>
      'Puede que un cambio en este círculo haya llegado a los demás sin que este teléfono lo sepa, así que puede que este teléfono esté desincronizado respecto al resto.';

  @override
  String get changeNoteReinviteOwed =>
      'Alguien a quien invitaste figura en este círculo, pero no puede unirse porque Haven no puede enviarle la invitación. Quita a esa persona y vuelve a añadirla.';

  @override
  String get changeNoteChangeUnrecorded =>
      'No se ha podido guardar un cambio en este círculo, así que no se ha enviado.';

  @override
  String get changeNoteQueuedChangeDropped =>
      'Se ha cancelado un cambio pendiente en este círculo porque ya no se podía hacer como se pidió. Puede que ya se haya hecho de otra forma.';

  @override
  String get changeNoteQueuedChangesHeld =>
      'Algunos cambios en este círculo siguen pendientes.';

  @override
  String get changeNoteQueuedRemovalDropped =>
      'Una eliminación que pediste en este círculo no se llegó a hacer. Cualquier persona que intentaste quitar podría seguir en el círculo.';

  @override
  String get changeNoteChangeWithdrawn =>
      'Un cambio de otra persona del círculo reemplazó a uno tuyo, así que el tuyo no se hizo. Si aún lo quieres, vuelve a hacerlo.';

  @override
  String get changeNoteWelcomeOwed =>
      'Haven no ha podido confirmar que se haya enviado una invitación a este círculo. Si la persona invitada no se ha unido, quítala y vuelve a añadirla para enviar una invitación nueva. Si eso no ayuda, puede que esa persona tenga que cambiar los relés en los que recibe invitaciones.';

  @override
  String get changeNoteWelcomeTooLarge =>
      'No se ha podido enviar una invitación a este círculo, porque ninguno de los relés en los que la persona invitada recibe invitaciones acepta una invitación tan grande. Volver a añadir a esa persona no servirá por sí solo. Primero, esa persona tiene que recibir invitaciones en un relé que acepte mensajes más grandes. Después, puedes quitarla y volver a añadirla.';

  @override
  String get changeNoteCircleFull =>
      'Se ha cancelado una invitación de este círculo que estaba pendiente de envío, porque el círculo no puede admitir a todas las personas que añadiría esa invitación. No se ha añadido a nadie.';

  @override
  String get changeNoteUnreadLocation =>
      'Algunas actualizaciones recientes enviadas a este círculo no se han podido abrir en este teléfono.';

  @override
  String get changeNoticeStillInCircleLabel => 'Todavía en el círculo:';

  @override
  String get changeNoticeRemoveAgain => 'Volver a quitar';

  @override
  String get changeNoticeReviewMembers => 'Revisar miembros';

  @override
  String get changeNoticeKeepMembers => 'Mantener en el círculo';

  @override
  String get changeNoticeKeepConfirmTitle => '¿Mantener en el círculo?';

  @override
  String get changeNoticeKeepConfirmBody =>
      'Haven dejará de pausar el uso compartido con este círculo a causa de esta eliminación. Cualquier persona que intentaste quitar y que aún esté en el círculo se quedará en él y podrá ver tu ubicación cada vez que Haven la comparta con este círculo.';

  @override
  String get changeNoticeKeepConfirmAction => 'Mantener';

  @override
  String circleMemberLastSeenMinutes(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Última ubicación hace $countString minutos',
      many: 'Última ubicación hace $countString minutos',
      one: 'Última ubicación hace $countString minuto',
    );
    return '$_temp0';
  }

  @override
  String get mapThisLocation => 'esta ubicación';

  @override
  String get mapMemberFallbackName => 'miembro';

  @override
  String mapOpenInAppleMapsTitle(String label) {
    return '¿Abrir $label en Apple Maps?';
  }

  @override
  String get mapOpenInAppleMapsBody =>
      'Solo se envía la coordenada del mapa a Apple Maps, nunca un nombre ni una identidad.';

  @override
  String get mapOpenInAppleMapsConfirm => 'Abrir en Apple Maps';

  @override
  String get mapOpenMapsError => 'No se pudo abrir Maps';

  @override
  String get mapControlsZoomIn => 'Acercar';

  @override
  String get mapControlsZoomOut => 'Alejar';

  @override
  String get mapControlsRecenter => 'Volver a centrar';

  @override
  String get mapControlsRecenterFab => 'Volver a centrar en mi ubicación';

  @override
  String get mapAttributionCreditsButton => 'Créditos y licencia del mapa';

  @override
  String get userLocationMarkerSemantics => 'Marcador de tu ubicación';

  @override
  String userLocationMarkerApproximateSemantics(int count) {
    final intl.NumberFormat countNumberFormat =
        intl.NumberFormat.decimalPattern(localeName);
    final String countString = countNumberFormat.format(count);

    String _temp0 = intl.Intl.pluralLogic(
      count,
      locale: localeName,
      other: 'Tu ubicación aproximada, de hace $countString minutos',
      many: 'Tu ubicación aproximada, de hace $countString minutos',
      one: 'Tu ubicación aproximada, de hace $countString minuto',
      zero: 'Tu ubicación aproximada, de hace menos de un minuto',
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
      other: 'hace $countString minutos',
      many: 'hace $countString minutos',
      one: 'hace $countString minuto',
    );
    return '$_temp0';
  }

  @override
  String memberMarkerNamedSemantics(String name) {
    return 'Marcador de miembro de $name';
  }

  @override
  String get memberMarkerGenericSemantics => 'Marcador de miembro';

  @override
  String memberMarkerLastSeenSemantics(String base, String age) {
    return '$base, visto por última vez $age';
  }

  @override
  String memberMarkerOffScreenSemantics(String name, String direction) {
    return '$name está fuera de pantalla hacia el $direction; toca para ver';
  }

  @override
  String memberMarkerOffScreenGenericSemantics(String direction) {
    return 'Un miembro está fuera de pantalla hacia el $direction; toca para ver';
  }

  @override
  String get compassNorth => 'norte';

  @override
  String get compassNorthEast => 'noreste';

  @override
  String get compassEast => 'este';

  @override
  String get compassSouthEast => 'sureste';

  @override
  String get compassSouth => 'sur';

  @override
  String get compassSouthWest => 'suroeste';

  @override
  String get compassWest => 'oeste';

  @override
  String get compassNorthWest => 'noroeste';

  @override
  String get commonAdd => 'Añadir';

  @override
  String get addRelaySheetTitleInbox => 'Añadir relé de bandeja de entrada';

  @override
  String get addRelaySheetTitleKeyPackage => 'Añadir relé de KeyPackage';

  @override
  String get addRelaySheetTitleProfile => 'Añadir relé de perfil';

  @override
  String get addRelaySheetHint => 'wss://relay.example.com';

  @override
  String get addRelaySheetPasteTooltip => 'Pegar desde el portapapeles';

  @override
  String get addRelaySheetErrorEmpty => 'Introduce una dirección de relé.';

  @override
  String get addRelaySheetErrorInsecureScheme =>
      'Usa wss:// para que el tráfico a este relé esté cifrado.';

  @override
  String get addRelaySheetErrorHasCredentials =>
      'La URL del relé no debe contener credenciales.';

  @override
  String get addRelaySheetErrorInvalidFormat =>
      'Introduce una dirección de relé como wss://relay.example.com.';

  @override
  String get avatarSemanticsLabel => 'Avatar de usuario';

  @override
  String avatarSemanticsFor(String initials) {
    return 'de $initials';
  }

  @override
  String get avatarSemanticsOnline => 'en línea';

  @override
  String get avatarSemanticsOffline => 'desconectado';
}
