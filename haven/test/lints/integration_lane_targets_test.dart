/// The integration lane builds exactly the targets it drives, and both
/// include the Welcome redelivery and the online onboarding scenarios.
///
/// The two lists are separate fields of its row in `tooling/e2e/lanes.json`
/// (`apks` builds, `drive` drives). A target built but never driven
/// reports nothing; one driven but never built fails at install, far from
/// its cause. The redelivery scenario is the one proof, on a device, that an
/// owed Welcome is sent again as the same event; the onboarding scenario is the
/// one run of first-run onboarding against relays. A lane that lost either
/// would stay green.
library;

import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

const _redelivery = 'integration_test/welcome_redelivery_test.dart';
const _onboarding = 'integration_test/onboarding_online_test.dart';

final Map<String, dynamic> _row =
    ((jsonDecode(File('../tooling/e2e/lanes.json').readAsStringSync())
                as Map<String, dynamic>)['lanes']
            as List)
        .cast<Map<String, dynamic>>()
        .singleWhere((lane) => lane['id'] == 'integration');

Set<String> _built() => {
  for (final apk in _row['apks'] as List) (apk as Map)['target'] as String,
};

Set<String> _driven() => {
  for (final drive in _row['drive'] as List)
    for (final word in (drive as Map)['argv'] as List)
      if ((word as String).contains('=')) word.substring(0, word.indexOf('=')),
};

void main() {
  test('the lane builds exactly the targets it drives', () {
    final driven = _driven();
    expect(driven, isNotEmpty);
    expect(_built(), driven);
  });

  test('the Welcome redelivery scenario is built and driven', () {
    expect(_driven(), contains(_redelivery));
    expect(_built(), contains(_redelivery));
  });

  test('the online onboarding scenario is built and driven', () {
    expect(_driven(), contains(_onboarding));
    expect(_built(), contains(_onboarding));
  });
}
