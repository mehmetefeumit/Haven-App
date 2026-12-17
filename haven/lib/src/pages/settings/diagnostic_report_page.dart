/// The Diagnostic report page: shows the user the exact report text and lets
/// them copy it (owner-directed 2026-11-28).
///
/// Haven sends the report nowhere. What the page shows is what Copy puts on
/// the clipboard, character for character, and nothing else leaves the page.
library;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:haven/l10n/app_localizations.dart';
import 'package:haven/src/providers/diagnostic_report_provider.dart';
import 'package:haven/src/test_keys.dart';
import 'package:haven/src/theme/theme.dart';
import 'package:lucide_icons_flutter/lucide_icons.dart';

/// Page showing the diagnostic report and a Copy button.
class DiagnosticReportPage extends ConsumerWidget {
  /// Creates the diagnostic report page.
  const DiagnosticReportPage({super.key});

  /// Confirms as the public-key copies do (`npub_qr_code.dart`).
  Future<void> _copy(BuildContext context, String text) async {
    final messenger = ScaffoldMessenger.of(context);
    final l10n = AppLocalizations.of(context);
    await HapticFeedback.mediumImpact();
    await Clipboard.setData(ClipboardData(text: text));
    if (!context.mounted) return;
    messenger.showSnackBar(
      SnackBar(
        content: Text(l10n.diagnosticReportCopied),
        duration: const Duration(seconds: 2),
        behavior: SnackBarBehavior.floating,
      ),
    );
  }

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final l10n = AppLocalizations.of(context);
    final theme = Theme.of(context);
    final report = ref.watch(diagnosticReportProvider);
    final text = report.valueOrNull?.render();

    return Scaffold(
      appBar: AppBar(title: Text(l10n.diagnosticReportTitle)),
      body: SafeArea(
        child: ListView(
          padding: const EdgeInsets.all(HavenSpacing.base),
          children: [
            Text(l10n.diagnosticReportIntro, style: theme.textTheme.bodyMedium),
            const SizedBox(height: HavenSpacing.sm),
            Text(
              l10n.diagnosticReportPrivacy,
              style: theme.textTheme.bodyMedium?.copyWith(
                fontWeight: FontWeight.w600,
              ),
            ),
            const SizedBox(height: HavenSpacing.base),
            if (text == null && report.hasError && !report.isLoading)
              Column(
                children: [
                  Text(
                    l10n.createCircleSomethingWentWrong,
                    textAlign: TextAlign.center,
                    style: theme.textTheme.bodyMedium,
                  ),
                  const SizedBox(height: HavenSpacing.sm),
                  OutlinedButton(
                    onPressed: () => ref.invalidate(diagnosticReportProvider),
                    child: Text(l10n.commonTryAgain),
                  ),
                ],
              )
            else if (text == null)
              Center(
                child: CircularProgressIndicator(
                  semanticsLabel: l10n.diagnosticReportBuilding,
                ),
              )
            else
              Card(
                child: Padding(
                  padding: const EdgeInsets.all(HavenSpacing.base),
                  // English `key: value` lines: laid out left to right in
                  // every locale, or an RTL layout moves the punctuation.
                  child: Directionality(
                    textDirection: TextDirection.ltr,
                    child: SelectableText(
                      text,
                      key: WidgetKeys.diagnosticReportText,
                      style: HavenTypography.monoStyle(
                        context,
                      ).copyWith(fontSize: 13),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
      // Pinned below the scrolling report, so Copy is in reach however long
      // the report runs.
      bottomNavigationBar: text == null
          ? null
          : SafeArea(
              child: Padding(
                padding: const EdgeInsets.all(HavenSpacing.base),
                child: FilledButton.icon(
                  key: WidgetKeys.diagnosticReportCopy,
                  onPressed: () => _copy(context, text),
                  icon: const Icon(LucideIcons.copy),
                  label: Text(l10n.diagnosticReportCopy),
                ),
              ),
            ),
    );
  }
}
