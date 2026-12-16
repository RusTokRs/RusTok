// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter_test/flutter_test.dart';
import 'package:graphql/client.dart';
import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';

void main() {
  GraphQlPagesRepository repository(List<Request> requests, Response response) =>
      GraphQlPagesRepository(
        client: GraphQLClient(
          cache: GraphQLCache(),
          link: Link.function((request, [forward]) {
            requests.add(request);
            return Stream.value(response);
          }),
        ),
        tenantId: 'tenant',
        locale: 'en',
      );

  Response data(Map<String, dynamic> value) =>
      Response(data: value, response: const {});
  Response errors(List<GraphQLError> list) =>
      Response(errors: list, response: const {});

  const pagePayload = <String, dynamic>{
    'id': 'page-1',
    'version': 3,
    'status': 'published',
    'effectiveLocale': 'en',
    'translation': <String, dynamic>{
      'locale': 'en',
      'title': 'Spring sale',
      'slug': 'spring-sale',
      'metaTitle': 'Spring',
      'metaDescription': 'Deals',
    },
    'landing': <String, dynamic>{
      'locale': 'en',
      'html': '<h1>Spring</h1><p>Hello</p>',
      'css': '.x{color:red}',
      'artifactHash': 'a'.repeat(64),
    },
  };

  test('page maps the Next read shape and omits the authoring body', () async {
    final requests = <Request>[];
    final repo = repository(requests, data(const {'pageBySlug': pagePayload}));

    final page = await repo.page('spring-sale');
    expect(page, isNotNull);
    expect(page!.id, 'page-1');
    expect(page.status, 'published');
    expect(page.translation?.title, 'Spring sale');
    expect(page.translation?.metaTitle, 'Spring');
    expect(page.landing?.html, '<h1>Spring</h1><p>Hello</p>');
    expect(page.landing?.artifactHash, 'a'.repeat(64));
    expect(requests.single.variables, <String, dynamic>{
      'slug': 'spring-sale',
      'locale': 'en',
      'tenantId': 'tenant',
    });
  });

  test('explicit null is absence while malformed data fails the read', () async {
    final missing = repository(<Request>[], data(const {'pageBySlug': null}));
    expect(await missing.page('missing'), isNull);

    final unknownStatus = repository(
      <Request>[],
      data(const {
        'pageBySlug': <String, dynamic>{'id': 'p', 'version': 1, 'status': 'redacted'}
      }),
    );
    await expectLater(unknownStatus.page('x'), throwsFormatException);

    final badLanding = repository(
      <Request>[],
      data(const {
        'pageBySlug': <String, dynamic>{
          'id': 'p',
          'version': 1,
          'status': 'published',
          'landing': <String, dynamic>{'locale': 'en', 'html': 7}
        }
      }),
    );
    await expectLater(badLanding.page('x'), throwsFormatException);

    final missingKey = repository(<Request>[], data(const {}));
    await expectLater(missingKey.page('x'), throwsFormatException);
  });

  test('home maps the assigned projection with locale-only variables', () async {
    final requests = <Request>[];
    final repo = repository(requests, data(const {
      'storefrontHomePage': <String, dynamic>{
        'title': 'Spring sale',
        'description': null,
        'landing': <String, dynamic>{
          'locale': 'en',
          'html': '<h1>Welcome</h1>',
          'css': '',
          'artifactHash': 'artifact',
        },
      }
    }));

    final home = await repo.home();
    expect(home, isNotNull);
    expect(home!.title, 'Spring sale');
    expect(home.description, isNull);
    expect(home.landing.html, '<h1>Welcome</h1>');
    // Next's STOREFRONT_HOME_PAGE_QUERY carries locale only; the tenant
    // travels in the request headers.
    expect(requests.single.variables, <String, dynamic>{'locale': 'en'});
  });

  test('home absence returns null while malformed payloads fail the read', () async {
    final absent = repository(<Request>[], data(const {'storefrontHomePage': null}));
    expect(await absent.home(), isNull);

    final noKey = repository(<Request>[], data(const {}));
    await expectLater(noKey.home(), throwsFormatException);

    final badTitle = repository(<Request>[], data(const {
      'storefrontHomePage': <String, dynamic>{
        'title': 7,
        'description': null,
        'landing': <String, dynamic>{
          'locale': 'en',
          'html': '',
          'css': '',
          'artifactHash': 'artifact',
        },
      }
    }));
    await expectLater(badTitle.home(), throwsFormatException);

    final noLanding = repository(<Request>[], data(const {
      'storefrontHomePage': <String, dynamic>{'title': null, 'description': null},
    }));
    await expectLater(noLanding.home(), throwsFormatException);
  });

  test('section home maps the released landing while failures are errors', () async {
    final requests = <Request>[];
    final repo = repository(requests, data(const {
      'storefrontSectionHome': <String, dynamic>{
        'locale': 'en',
        'html': '<h1>Shop landing</h1>',
        'css': '.x{color:red}',
        'artifactHash': 'c'.repeat(64),
      },
    }));

    final landing = await repo.sectionHome('SHOP');
    expect(landing, isNotNull);
    expect(landing!.html, '<h1>Shop landing</h1>');
    expect(landing.css, '.x{color:red}');
    expect(landing.artifactHash, 'c'.repeat(64));
    // Section + locale are the only inputs; the tenant travels in headers.
    expect(requests.single.variables, <String, dynamic>{'section': 'SHOP', 'locale': 'en'});

    final absent = repository(<Request>[], data(const {'storefrontSectionHome': null}));
    expect(await absent.sectionHome('SHOP'), isNull);

    final incomplete = repository(<Request>[], data(const {}));
    await expectLater(incomplete.sectionHome('SHOP'), throwsFormatException);

    // A partial response is a failed read, never a missing landing.
    final failed = repository(<Request>[], errors(const [GraphQLError(message: 'channel disabled')]));
    await expectLater(failed.sectionHome('SHOP'), throwsA(isA<FormatException>()));
  });

  test('a failed owner read surfaces as an error, not an empty page', () async {
    final repo = repository(
      <Request>[],
      errors(const [GraphQLError(message: 'channel disabled')]),
    );
    await expectLater(repo.page('x'), throwsA(isA<OperationException>()));
  });
}
