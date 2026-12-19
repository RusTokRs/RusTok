// Type-only workaround for the pinned next-fluent version. Filter the source
// keys by prefix before remapping them; mapping the whole catalog at each
// namespaced call hits the compiler's instantiation limit in this host.
// Reuse the pinned declaration for argument handling and translator methods.
import type { Translations } from '../../node_modules/@rustok/next-fluent/dist/types.js';

type DottedNamespace<N extends string> = N extends `${infer Head}-${infer Tail}`
  ? `${Head}.${DottedNamespace<Tail>}`
  : N;
type DashedNamespace<N extends string> = N extends `${infer Head}.${infer Tail}`
  ? `${Head}-${DashedNamespace<Tail>}`
  : N;
type NamespacePrefix<N extends string> =
  N | DottedNamespace<N> | DashedNamespace<N>;
type NamespaceSuffix<K extends string, N extends string> = N extends unknown
  ? K extends `${N}.${infer Rest}` | `${N}-${infer Rest}`
    ? Rest
    : never
  : never;

type Namespaced<Map, N extends string> = {
  [
    K in Extract<keyof Map, string> &
      `${NamespacePrefix<N>}${'.' | '-'}${string}` as NamespaceSuffix<
      K,
      NamespacePrefix<N>
    >
  ]: Map[K];
};

type AdminNamespaceTranslation<N extends string> = Translations<
  Extract<keyof Namespaced<FluentMessages, N>, string>,
  Namespaced<FluentMessages, N>,
  keyof FluentMessageAttributes extends never
    ? undefined
    : Namespaced<FluentMessageAttributes, N>
>;

declare module '@rustok/next-fluent/client' {
  function useTranslations<N extends string>(
    namespace: N
  ): AdminNamespaceTranslation<N>;
}

declare module '@rustok/next-fluent/server' {
  function getTranslations<N extends string>(
    namespace: N
  ): Promise<AdminNamespaceTranslation<N>>;
}
