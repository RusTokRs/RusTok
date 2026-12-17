// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'dart:convert';

import 'package:flutter/material.dart';

import 'section_home_slots.dart';

/// Structural landing renderer for the owner's sanitized publish output.
///
/// The static-publish policy (`rustok-page-builder::static_publish_policy`)
/// fails closed on a fixed tag allow-list and strips scripts, iframes and
/// event handlers, so the markup this parser meets is a bounded subset —
/// never arbitrary HTML. The renderer maps that subset onto native Flutter
/// widgets instead of a web view:
///
/// - The landing stylesheet is not applied in v1: content travels verbatim
///   (text and structure) under the storefront theme, mirroring how the
///   other mobile surfaces render the same copy with mobile layout.
/// - Form controls and media players (`form`, `input`, `select`,
///   `textarea`, `option`, `audio`, `video`) are not expressible without
///   the Fly action bridge and are skipped; `button` renders inert.
/// - Internal `/…` links navigate through [onOpenPath] (the host maps them
///   onto mounted routes); external links stay visible without a tap
///   action because the sandbox has no URL launcher.

sealed class LandingNode {
  const LandingNode();
}

class LandingText extends LandingNode {
  const LandingText(this.text);
  final String text;
}

class LandingElement extends LandingNode {
  const LandingElement(
    this.tag, {
    this.attributes = const <String, String>{},
    this.children = const <LandingNode>[],
  });
  final String tag;
  final Map<String, String> attributes;
  final List<LandingNode> children;
}

/// A resolved shop-catalog marker: the plan reader substituted the live
/// host widget into the published marker position before rendering.
class LandingSlot extends LandingNode {
  const LandingSlot(this.widget);
  final Widget widget;
}

/// Tags the static-publish allow-list refuses outright; they can never
/// appear in a published landing and are dropped if they do.
const _kVoidTags = <String>{'br', 'hr', 'img', 'input', 'source'};

/// Decodes the entity set that survives sanitization (named plus numeric
/// references) so text travels verbatim to the widget tree.
String decodeLandingEntities(String text) {
  if (!text.contains('&')) return text;
  const named = <String, String>{
    '&amp;': '&',
    '&lt;': '<',
    '&gt;': '>',
    '&quot;': '"',
    '&#34;': '"',
    '&apos;': "'",
    '&#39;': "'",
    '&nbsp;': ' ',
  };
  final buffer = StringBuffer();
  var index = 0;
  while (index < text.length) {
    final amp = text.indexOf('&', index);
    if (amp < 0) {
      buffer.write(text.substring(index));
      break;
    }
    buffer.write(text.substring(index, amp));
    final semi = text.indexOf(';', amp);
    if (semi < 0 || semi - amp > 10) {
      buffer.write('&');
      index = amp + 1;
      continue;
    }
    final entity = text.substring(amp, semi + 1);
    final replacement = named[entity] ??
        (entity.startsWith('&#x') || entity.startsWith('&#X')
            ? _decodeNumeric(entity.substring(3, entity.length - 1), radix: 16)
            : entity.startsWith('&#')
                ? _decodeNumeric(entity.substring(2, entity.length - 1), radix: 10)
                : null);
    if (replacement == null) {
      buffer.write(entity);
    } else {
      buffer.write(replacement);
    }
    index = semi + 1;
  }
  return buffer.toString();
}

String? _decodeNumeric(String digits, {required int radix}) {
  final code = int.tryParse(digits, radix: radix);
  if (code == null || code <= 0 || code > 0x10FFFF) return null;
  return String.fromCharCode(code);
}

/// Parses the sanitized landing markup into a node tree. The tokenizer is
/// deliberately tolerant (stray `<` stays text, unclosed tags auto-close)
/// because the owner already guarantees the document shape; malformed
/// markup must degrade to visible text, never to a blank screen.
List<LandingNode> parseLandingHtml(String html) {
  final root = <LandingNode>[];
  final stack = <LandingElement>[];
  var index = 0;
  void emitText(String raw) {
    if (raw.isEmpty) return;
    final decoded = decodeLandingEntities(raw);
    final children = stack.isEmpty ? root : stack.last.children;
    if (children.isNotEmpty && children.last is LandingText) {
      final merged = (children.last as LandingText).text + decoded;
      children[children.length - 1] = LandingText(merged);
    } else {
      children.add(LandingText(decoded));
    }
  }

  void emitElement(String tag, Map<String, String> attributes) {
    final element = LandingElement(tag, attributes: attributes, children: <LandingNode>[]);
    if (stack.isEmpty) {
      root.add(element);
    } else {
      stack.last.children.add(element);
    }
    if (!_kVoidTags.contains(tag)) stack.add(element);
  }

  while (index < html.length) {
    final open = html.indexOf('<', index);
    if (open < 0) {
      emitText(html.substring(index));
      break;
    }
    if (open > index) emitText(html.substring(index, open));
    if (html.startsWith('<!--', open)) {
      final end = html.indexOf('-->', open + 4);
      index = end < 0 ? html.length : end + 3;
      continue;
    }
    final close = html.indexOf('>', open);
    if (close < 0) {
      emitText(html.substring(open));
      break;
    }
    var inner = html.substring(open + 1, close).trim();
    if (inner.startsWith('/')) {
      final tag = inner.substring(1).trim().toLowerCase();
      for (var i = stack.length - 1; i >= 0; i--) {
        if (stack[i].tag == tag) {
          stack.removeRange(i, stack.length);
          break;
        }
      }
      index = close + 1;
      continue;
    }
    if (inner.isEmpty || !RegExp(r'^[A-Za-z]').hasMatch(inner)) {
      // A stray `<` (e.g. "a < b") stays literal text.
      emitText('<');
      index = open + 1;
      continue;
    }
    var selfClosing = false;
    if (inner.endsWith('/')) {
      selfClosing = true;
      inner = inner.substring(0, inner.length - 1).trimRight();
    }
    final tagMatch = RegExp(r'^([A-Za-z][A-Za-z0-9-]*)').firstMatch(inner)!;
    final rest = inner.substring(tagMatch.end);
    if (rest.contains('<')) {
      // "a < b" style stray markup: keep the bracket as text.
      emitText('<');
      index = open + 1;
      continue;
    }
    final tag = tagMatch.group(1)!.toLowerCase();
    final attributes = _parseAttributes(rest);
    if (selfClosing || _kVoidTags.contains(tag)) {
      // Void tags never take children, so emit without pushing a frame.
      final element = LandingElement(tag, attributes: attributes);
      if (stack.isEmpty) {
        root.add(element);
      } else {
        stack.last.children.add(element);
      }
    } else {
      emitElement(tag, attributes);
    }
    index = close + 1;
  }
  // Auto-close anything the markup left open.
  return root;
}

Map<String, String> _parseAttributes(String source) {
  final attributes = <String, String>{};
  final pattern = RegExp(r'''([A-Za-z_:][-A-Za-z0-9_:.]*)\s*(?:=\s*("[^"]*"|'[^']*'|[^\s"'=<>`]+))?''');
  for (final match in pattern.allMatches(source)) {
    final name = match.group(1)!.toLowerCase();
    var value = match.group(2) ?? '';
    if (value.length >= 2 && (value.startsWith('"') && value.endsWith('"') ||
        value.startsWith("'") && value.endsWith("'"))) {
      value = value.substring(1, value.length - 1);
    }
    attributes[name] = decodeLandingEntities(value);
  }
  return attributes;
}

/// Renders the parsed landing as a vertical stack of native widgets.
/// [onOpenPath] receives internal `/…` link targets for the host to route.
///
/// [shopCatalog] sinks live channel content into the published
/// shop-catalog markers exactly like web's `PublishedShopCatalogPortal`:
/// dedicated markers (categories, first valid arrival) win over a
/// combined marker, and a landing without a usable slot renders exactly
/// as published.
Widget buildLandingView(
  List<LandingNode> nodes, {
  required ValueChanged<String> onOpenPath,
  PublishedShopCatalogSlots? shopCatalog,
}) {
  var tree = nodes;
  if (shopCatalog != null) {
    tree = _substituteShopSlots(
      nodes,
      _findShopCatalogTargets(nodes),
      shopCatalog,
    );
  }
  return Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: <Widget>[
      for (final node in tree) _buildBlock(node, onOpenPath),
    ],
  );
}

class _NewProductsTarget {
  const _NewProductsTarget(this.node, this.arrival);
  final LandingElement node;
  final ShopArrival arrival;
}

class _ShopCatalogTargets {
  LandingElement? categories;
  LandingElement? combined;
  _NewProductsTarget? newProducts;
  bool get hasDedicated => categories != null || newProducts != null;
}

/// First empty marker of each kind in document order, mirroring web's
/// `firstEmptyTargets`: page-builder roots never leak their own markers
/// and only comment/whitespace-only marker divs are eligible.
_ShopCatalogTargets _findShopCatalogTargets(List<LandingNode> nodes) {
  final targets = _ShopCatalogTargets();
  void visit(LandingNode node, bool underPageBuilderRoot) {
    if (node is! LandingElement) return;
    final rooted = underPageBuilderRoot ||
        node.attributes.containsKey('data-fly-page-body') ||
        node.attributes.containsKey('data-rustok-page-builder-storefront');
    if (rooted) return;
    if (node.tag == 'div' && isEmptyMarker(node)) {
      final marker = node.attributes[SHOP_CATALOG_ATTRIBUTE];
      if (marker == shopCatalogCombinedMarker) {
        targets.combined ??= node;
      } else if (marker == shopCatalogCategoriesMarker) {
        targets.categories ??= node;
      } else {
        final arrival = readShopArrival(
          marker,
          node.attributes[SHOP_CATALOG_CATEGORY_ATTRIBUTE],
        );
        if (arrival != null && targets.newProducts == null) {
          targets.newProducts = _NewProductsTarget(node, arrival);
        }
      }
    }
    for (final child in node.children) visit(child, rooted);
  }

  for (final node in nodes) visit(node, false);
  return targets;
}

/// Rebuilds the tree with resolved markers replaced by their live
/// widget; unresolved targets stay published (empty) exactly like web.
List<LandingNode> _substituteShopSlots(
  List<LandingNode> nodes,
  _ShopCatalogTargets targets,
  PublishedShopCatalogSlots slots,
) {
  LandingNode substitute(LandingNode node) {
    if (node is! LandingElement) return node;
    if (identical(node, targets.categories) && slots.categories != null) {
      return LandingSlot(slots.categories!);
    }
    final newsTarget = targets.newProducts;
    if (newsTarget != null &&
        identical(node, newsTarget.node) &&
        slots.arrival == newsTarget.arrival &&
        slots.newProducts != null) {
      return LandingSlot(slots.newProducts!);
    }
    if (identical(node, targets.combined) &&
        !targets.hasDedicated &&
        slots.allowCombined) {
      return LandingSlot(Padding(
        padding: const EdgeInsets.only(top: 16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            if (slots.categories != null) slots.categories!,
            if (slots.newProducts != null) slots.newProducts!,
          ],
        ),
      ));
    }
    final children = <LandingNode>[];
    var changed = false;
    for (final child in node.children) {
      final rebuilt = substitute(child);
      if (!identical(rebuilt, child)) changed = true;
      children.add(rebuilt);
    }
    if (!changed) return node;
    return LandingElement(
      node.tag,
      attributes: node.attributes,
      children: children,
    );
  }

  return <LandingNode>[for (final node in nodes) substitute(node)];
}

TextStyle _headingStyle(BuildContext context, int level) {
  final theme = Theme.of(context);
  return switch (level) {
    1 => theme.textTheme.headlineMedium!,
    2 => theme.textTheme.titleLarge!,
    3 => theme.textTheme.titleMedium!,
    4 => theme.textTheme.titleSmall!,
    5 => theme.textTheme.bodyLarge!,
    _ => theme.textTheme.bodyMedium!,
  };
}

Widget _buildBlock(LandingNode node, ValueChanged<String> onOpenPath) {
  if (node is LandingSlot) return node.widget;
  if (node is LandingText) {
    final text = node.text;
    if (text.trim().isEmpty) return const SizedBox.shrink();
    return Builder(builder: (context) => Padding(
          padding: const EdgeInsets.symmetric(vertical: 4),
          child: Text(decodeLandingEntities(text), style: Theme.of(context).textTheme.bodyMedium),
        ));
  }
  final element = node as LandingElement;
  switch (element.tag) {
    case 'h1':
    case 'h2':
    case 'h3':
    case 'h4':
    case 'h5':
    case 'h6':
      final level = int.parse(element.tag.substring(1));
      return Builder(builder: (context) => Padding(
            padding: const EdgeInsets.only(top: 16, bottom: 8),
            child: Text.rich(
              _inlineSpan(context, element.children, style: _headingStyle(context, level), onOpenPath: onOpenPath),
              style: _headingStyle(context, level),
            ),
          ));
    case 'p':
      return Builder(builder: (context) => Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: Text.rich(
              _inlineSpan(context, element.children, style: Theme.of(context).textTheme.bodyMedium!, onOpenPath: onOpenPath),
              style: Theme.of(context).textTheme.bodyMedium,
            ),
          ));
    case 'ul':
    case 'ol':
      final ordered = element.tag == 'ol';
      var number = 0;
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            for (final child in element.children)
              if (child is LandingElement && child.tag == 'li')
                _listItem(child: child, ordered: ordered, index: ++number, onOpenPath: onOpenPath),
          ],
        ),
      );
    case 'li':
      // An `li` outside its list still renders its content.
      return Builder(builder: (context) => Padding(
            padding: const EdgeInsets.symmetric(vertical: 4),
            child: Text.rich(
              _inlineSpan(context, element.children, style: Theme.of(context).textTheme.bodyMedium!, onOpenPath: onOpenPath),
              style: Theme.of(context).textTheme.bodyMedium,
            ),
          ));
    case 'blockquote':
      return Builder(builder: (context) => Container(
            margin: const EdgeInsets.symmetric(vertical: 8),
            padding: const EdgeInsets.only(left: 12),
            decoration: BoxDecoration(
              border: Border(
                left: BorderSide(color: Theme.of(context).dividerColor, width: 3),
              ),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: <Widget>[
                for (final child in element.children) _buildBlock(child, onOpenPath),
              ],
            ),
          ));
    case 'figure':
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            for (final child in element.children) _buildBlock(child, onOpenPath),
          ],
        ),
      );
    case 'figcaption':
      return Builder(builder: (context) => Padding(
            padding: const EdgeInsets.only(top: 4, bottom: 8),
            child: Text.rich(
              _inlineSpan(context, element.children, style: Theme.of(context).textTheme.bodySmall!, onOpenPath: onOpenPath),
              style: Theme.of(context).textTheme.bodySmall,
            ),
          ));
    case 'hr':
      return const Padding(padding: EdgeInsets.symmetric(vertical: 12), child: Divider(height: 1));
    case 'img':
      return _image(element);
    case 'picture':
      // The responsive wrapper is meaningless without `srcset` selection;
      // render the child `img` it carries.
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          for (final child in element.children) _buildBlock(child, onOpenPath),
        ],
      );
    case 'button':
      return Builder(builder: (context) => Padding(
            padding: const EdgeInsets.symmetric(vertical: 8),
            child: FilledButton.tonal(
              onPressed: null,
              child: Text.rich(
                _inlineSpan(context, element.children, style: Theme.of(context).textTheme.labelLarge!, onOpenPath: onOpenPath),
                style: Theme.of(context).textTheme.labelLarge,
              ),
            ),
          ));
    case 'label':
      return Builder(builder: (context) => Padding(
            padding: const EdgeInsets.symmetric(vertical: 4),
            child: Text.rich(
              _inlineSpan(context, element.children, style: Theme.of(context).textTheme.bodyMedium!, onOpenPath: onOpenPath),
              style: Theme.of(context).textTheme.bodyMedium,
            ),
          ));
    case 'form':
    case 'input':
    case 'select':
    case 'textarea':
    case 'option':
    case 'audio':
    case 'video':
    case 'source':
      // Form controls and media players depend on the Fly action bridge
      // and are not expressible on mobile (documented v1 scope).
      return const SizedBox.shrink();
    default:
      // Structural wrappers (div/section/article/aside/header/footer/main/
      // nav/span/strong/em/small/a…) stack their children as blocks.
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          for (final child in element.children) _buildBlock(child, onOpenPath),
        ],
      );
  }
}

Widget _listItem({
  required LandingElement child,
  required bool ordered,
  required int index,
  required ValueChanged<String> onOpenPath,
}) {
  return Builder(builder: (context) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 4),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            SizedBox(
              width: 28,
              child: Text(
                ordered ? '$index.' : '•',
                style: Theme.of(context).textTheme.bodyMedium,
              ),
            ),
            Expanded(
              child: Text.rich(
                _inlineSpan(context, child.children, style: Theme.of(context).textTheme.bodyMedium!, onOpenPath: onOpenPath),
                style: Theme.of(context).textTheme.bodyMedium,
              ),
            ),
          ],
        ),
      ));
}

Widget _image(LandingElement element) {
  final src = element.attributes['src'] ?? '';
  final alt = element.attributes['alt'];
  if (src.isEmpty) return const SizedBox.shrink();
  final Widget image;
  if (src.startsWith('data:image/')) {
    final comma = src.indexOf(',');
    final meta = src.substring('data:image/'.length, comma < 0 ? src.length : comma);
    final base64Part = comma < 0 ? '' : src.substring(comma + 1);
    final bytes = comma < 0 || !meta.contains('base64')
        ? null
        : _decodeBase64(base64Part);
    image = bytes == null || bytes.isEmpty
        ? const SizedBox.shrink()
        : Image.memory(bytes, fit: BoxFit.contain, errorBuilder: _imageFallback);
  } else if (src.startsWith('http://') || src.startsWith('https://')) {
    image = Image.network(src, fit: BoxFit.contain, errorBuilder: _imageFallback);
  } else {
    // Relative and other references have no fetch base on mobile.
    return const SizedBox.shrink();
  }
  return Padding(
    padding: const EdgeInsets.symmetric(vertical: 8),
    child: Semantics(image: true, label: alt ?? '', child: image),
  );
}

Widget _imageFallback(BuildContext context, Object error, StackTrace? stackTrace) =>
    const SizedBox(height: 120, child: ColoredBox(color: Color(0x11000000)));

List<int>? _decodeBase64(String input) {
  try {
    return base64Decode(input);
  } catch (_) {
    return null;
  }
}

/// Builds the inline span tree for text-heavy elements: text, `strong`,
/// `em`, `small`, `a`, `br` and nested inline markup become one flowing
/// paragraph instead of stacked block widgets.
InlineSpan _inlineSpan(
  BuildContext context,
  List<LandingNode> nodes, {
  required TextStyle style,
  required ValueChanged<String> onOpenPath,
}) {
  final children = <InlineSpan>[];
  for (final node in nodes) {
    if (node is LandingText) {
      children.add(TextSpan(text: node.text));
      continue;
    }
    final element = node as LandingElement;
    switch (element.tag) {
      case 'strong':
      case 'b':
        children.add(TextSpan(
          style: style.copyWith(fontWeight: FontWeight.bold),
          children: [_inlineSpan(context, element.children, style: style, onOpenPath: onOpenPath)],
        ));
      case 'em':
      case 'i':
        children.add(TextSpan(
          style: style.copyWith(fontStyle: FontStyle.italic),
          children: [_inlineSpan(context, element.children, style: style, onOpenPath: onOpenPath)],
        ));
      case 'small':
        children.add(TextSpan(
          style: style.copyWith(fontSize: (style.fontSize ?? 14) - 2),
          children: [_inlineSpan(context, element.children, style: style, onOpenPath: onOpenPath)],
        ));
      case 'code':
        children.add(TextSpan(
          style: style.copyWith(fontFamily: 'monospace'),
          children: [_inlineSpan(context, element.children, style: style, onOpenPath: onOpenPath)],
        ));
      case 'br':
        children.add(const TextSpan(text: '\n'));
      case 'a':
        final href = element.attributes['href'] ?? '';
        final internal = href.startsWith('/') && !href.startsWith('//');
        children.add(TextSpan(
          style: style.copyWith(
            decoration: TextDecoration.underline,
            color: internal ? Theme.of(context).colorScheme.primary : null,
          ),
          children: [_inlineSpan(context, element.children, style: style, onOpenPath: onOpenPath)],
          onTap: internal ? () => onOpenPath(href) : null,
        ));
      case 'span':
      case 'label':
        children.add(_inlineSpan(context, element.children, style: style, onOpenPath: onOpenPath));
      default:
        // Block-level surprises inside a paragraph keep their text.
        children.add(_inlineSpan(context, element.children, style: style, onOpenPath: onOpenPath));
    }
  }
  return TextSpan(style: style, children: children);
}
