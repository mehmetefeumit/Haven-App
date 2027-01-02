/// What the app forgets once a circle is known to be left
/// (`forgetLeftCirclesProvider`). That each path which learns of it calls this
/// once is held beside the path: the press in `leave_circle_test.dart`, the
/// carry-ons and the migration in `maintenance_scheduler_provider_test.dart`.
library;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:haven/src/providers/circle_left_provider.dart';
import 'package:haven/src/providers/circles_provider.dart';
import 'package:haven/src/providers/service_providers.dart';
import 'package:haven/src/services/leaver_backstop.dart' show LeftCircle;

import '../mocks/background_task_fakes.dart' show FakeLocationSharingService;
import '../mocks/mock_circle_service.dart';

const LeftCircle _one = (mlsGroupId: [7, 7, 7], nostrGroupId: [8, 8, 8]);
const LeftCircle _two = (mlsGroupId: [5, 5, 5], nostrGroupId: [6, 6, 6]);

void main() {
  late FakeLocationSharingService sharing;
  late MockCircleService circles;
  late ProviderContainer container;
  late int listReads;

  setUp(() async {
    sharing = FakeLocationSharingService();
    circles = MockCircleService();
    listReads = 0;
    container = ProviderContainer(
      overrides: [
        locationSharingServiceProvider.overrideWithValue(sharing),
        circleServiceProvider.overrideWithValue(circles),
        circlesProvider.overrideWith((ref) async {
          listReads++;
          return const [];
        }),
      ],
    );
    addTearDown(container.dispose);
    container.listen(circlesProvider, (_, _) {});
    await container.read(circlesProvider.future);
    expect(listReads, 1, reason: 'premise: the list is on screen');
  });

  Future<void> forget(List<LeftCircle> left) async {
    await container.read(forgetLeftCirclesProvider)(left);
    await container.read(circlesProvider.future);
  }

  test('every circle of a batch loses its positions, and the list is read '
      'again once', () async {
    await forget(const [_one, _two]);

    expect(sharing.removed, [_one.mlsGroupId, _two.mlsGroupId]);
    expect(listReads, 2);
  });

  test('the selection goes only with its own circle, and is stored as no '
      'choice', () async {
    container.read(selectedCircleIdProvider.notifier).state = const [1];
    await forget(const [_one]);
    expect(container.read(selectedCircleIdProvider), const [1]);

    container.read(selectedCircleIdProvider.notifier).state = const [5, 5, 5];
    await forget(const [_one, _two]);
    expect(container.read(selectedCircleIdProvider), isNull);
    expect(circles.selectionWrites, isEmpty);
  });

  test('a circle two paths both learn of is forgotten without harm to a '
      'selection made in between', () async {
    container.read(selectedCircleIdProvider.notifier).state = const [7, 7, 7];
    await forget(const [_one]);
    container.read(selectedCircleIdProvider.notifier).state = const [1];
    await forget(const [_one]);
    expect(container.read(selectedCircleIdProvider), const [1]);
  });

  test('no circle left touches nothing', () async {
    await forget(const []);
    expect(sharing.removed, isEmpty);
    expect(listReads, 1);
  });
}
