'use client';

import {
  Fragment,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode
} from 'react';
import {
  settingsStringInputs,
  formatSettingsJson,
  settingsChoices,
  mergeSettingsJson,
  redactSettingsKeys,
  submitSettingsJson,
  parseSettingsObject
} from './module-settings-json';
import type { BeginWorkspaceWrite } from './workspace-command';
import { toast } from '@/shared/ui/toast/store';
import { useLocale, useTranslations } from '@rustok/next-fluent/client';

import { Badge } from '@/shared/ui/shadcn/badge';
import { Button } from '@/shared/ui/shadcn/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle
} from '@/shared/ui/shadcn/dialog';
import { Input } from '@/shared/ui/shadcn/input';
import { Label } from '@/shared/ui/shadcn/label';
import { Switch } from '@/shared/ui/shadcn/switch';
import { Textarea } from '@/shared/ui/shadcn/textarea';
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue
} from '@/shared/ui/shadcn/select';
import {
  updateModuleSettings,
  type GqlOpts,
  type ModuleSettingField
} from '@/shared/api/modules';

interface ModuleSettingsFieldsContext {
  settingsText: string;
  onSettingsTextChange: (value: string) => void;
  onFieldValidityChange: (field: string, valid: boolean) => void;
  disabled: boolean;
  visibleSettingKeys: readonly string[];
}

interface PendingSettingsWrite {
  slug: string;
  settings: string;
  snapshot: string;
  visibility: string;
  revision: number;
  key: string;
  identity: string;
  opts: GqlOpts;
  invalidated: boolean;
}

function matchesSettingsContext(
  operation: PendingSettingsWrite,
  slug: string,
  snapshot: string,
  visibility: string,
  revision: number,
  opts: GqlOpts
) {
  return (
    operation.slug === slug &&
    operation.snapshot === snapshot &&
    operation.visibility === visibility &&
    operation.revision === revision &&
    operation.opts.token === opts.token &&
    operation.opts.tenantSlug === opts.tenantSlug &&
    operation.opts.tenantId === opts.tenantId &&
    operation.opts.expectedSessionId === opts.expectedSessionId &&
    operation.opts.locale === opts.locale &&
    operation.opts.graphqlUrl === opts.graphqlUrl &&
    operation.opts.graphql === opts.graphql
  );
}

interface ModuleSettingsDialogProps {
  moduleSlug: string;
  initialSettings: string;
  expectedRevision: number;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  beginWrite: BeginWorkspaceWrite;
  writeBlocked?: boolean;
  onSaved?: (
    moduleSlug: string,
    newSettings: string,
    newRevision: number
  ) => void;
  apiOpts?: GqlOpts;
  settingsSchema?: ModuleSettingField[];
  enabledModules?: readonly string[];
  settingsFields?: (context: ModuleSettingsFieldsContext) => ReactNode;
  settingsExtension?: (context: ModuleSettingsFieldsContext) => ReactNode;
}

export function ModuleSettingsDialog({
  moduleSlug,
  initialSettings,
  expectedRevision,
  open,
  onOpenChange,
  onSaved,
  beginWrite,
  writeBlocked = false,
  apiOpts = {},
  settingsSchema = [],
  enabledModules = [],
  settingsFields,
  settingsExtension
}: ModuleSettingsDialogProps) {
  const t = useTranslations('modules');
  const locale = useLocale();
  const homeSettingLabels = {
    pages: 'settings.websiteHomepage',
    commerce: 'settings.shopHomepage',
    blog: 'settings.blogHomepage',
    forum: 'settings.forumHomepage'
  } as const;
  const homeSettingLabel = Object.hasOwn(homeSettingLabels, moduleSlug)
    ? homeSettingLabels[moduleSlug as keyof typeof homeSettingLabels]
    : undefined;
  const activeModules = new Set(enabledModules);
  const hiddenKeys = settingsSchema
    .filter((field) =>
      field.requiredModules?.some((module) => !activeModules.has(module))
    )
    .map((field) => field.key)
    .sort();
  const visibility = JSON.stringify(hiddenKeys);
  const visibleSchema = settingsSchema.filter(
    (field) => !hiddenKeys.includes(field.key)
  );
  const draftScope = JSON.stringify([
    moduleSlug,
    initialSettings,
    expectedRevision,
    visibility
  ]);
  function initialDraft() {
    try {
      return formatSettingsJson(
        redactSettingsKeys(initialSettings, hiddenKeys),
        true
      );
    } catch {
      // Never reveal a potentially hidden owner field from an invalid document.
      return hiddenKeys.length ? '' : initialSettings;
    }
  }
  const initialText = initialDraft();
  const [draft, setDraft] = useState(() => ({
    visibility,
    scope: draftScope,
    text: initialText
  }));
  const visibilityChanged = draft.visibility !== visibility;
  const settingsText = draft.scope === draftScope ? draft.text : initialText;
  const localePrefixKey = 'hide_storefront_locale_prefix';
  const localePrefixSetting =
    moduleSlug === 'channel' &&
    visibleSchema.some(
      (field) => field.key === localePrefixKey && field.type === 'boolean'
    );
  let hideLocalePrefix: boolean | undefined;
  if (localePrefixSetting) {
    try {
      hideLocalePrefix =
        parseSettingsObject(settingsText)[localePrefixKey] === true;
    } catch {
      /* A malformed draft is not safe to mutate from the switch. */
    }
  }

  function setSettingsText(text: string) {
    try {
      text = redactSettingsKeys(text, hiddenKeys);
    } catch {
      // Permit editing incomplete JSON; submission always validates and redacts it.
    }
    setDraft({ visibility, scope: draftScope, text });
  }
  const [isSaving, setIsSaving] = useState(false);
  // React state is not a synchronous mutex: two events can arrive before the
  // disabled button renders. This guard is in-memory, not durable recovery.
  const savingRef = useRef(false);
  // Retain the exact operation while this dialog exists. A lost response is
  // not permission to issue a new operation against the same revision.
  const pendingWrite = useRef<PendingSettingsWrite | null>(null);
  const currentContext = useRef({
    moduleSlug,
    initialSettings,
    visibility,
    expectedRevision,
    apiOpts,
    open
  });
  useLayoutEffect(() => {
    currentContext.current = {
      moduleSlug,
      initialSettings,
      visibility,
      expectedRevision,
      apiOpts,
      open
    };
    const operation = pendingWrite.current;
    if (
      operation &&
      (!open ||
        !matchesSettingsContext(
          operation,
          moduleSlug,
          initialSettings,
          visibility,
          expectedRevision,
          apiOpts
        ))
    )
      operation.invalidated = true;
  });
  const mountedRef = useRef(false);
  useLayoutEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const [jsonError, setJsonError] = useState<string | null>(null);
  const [writeUnconfirmed, setWriteUnconfirmed] = useState(false);
  const [invalidFields, setInvalidFields] = useState<Set<string>>(
    () => new Set()
  );
  const hasInvalidFields = invalidFields.size > 0;
  const contextChanged =
    !!pendingWrite.current &&
    (pendingWrite.current.invalidated ||
      !matchesSettingsContext(
        pendingWrite.current,
        moduleSlug,
        initialSettings,
        visibility,
        expectedRevision,
        apiOpts
      ));
  const lockedDraft = writeUnconfirmed || contextChanged;

  useEffect(() => {
    if (open && visibilityChanged) onOpenChange(false);
  }, [onOpenChange, open, visibilityChanged]);

  useEffect(() => {
    if (open && visibilityChanged) return;
    setInvalidFields(new Set());
    if (pendingWrite.current) return;
    setWriteUnconfirmed(false);
    setDraft({ visibility, scope: draftScope, text: initialText });
    setJsonError(null);
  }, [draftScope, initialText, open, visibility, visibilityChanged]);

  const handleFormatJson = () => {
    try {
      setSettingsText(formatSettingsJson(settingsText, true));
      setJsonError(null);
      toast.success('JSON formatted');
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Invalid JSON';
      setJsonError(msg);
      toast.error('Invalid JSON structure');
    }
  };

  const handleSave = async () => {
    if (
      savingRef.current ||
      writeBlocked ||
      hasInvalidFields ||
      contextChanged ||
      visibilityChanged
    )
      return;
    let operation = pendingWrite.current;
    let normalized: string | undefined;
    if (!operation) {
      try {
        normalized = submitSettingsJson(
          settingsText.trim(),
          initialSettings,
          hiddenKeys
        );
        setJsonError(null);
      } catch (err) {
        const msg = err instanceof Error ? err.message : 'Invalid JSON';
        setJsonError(msg);
        toast.error('Cannot save: Invalid JSON structure');
        return;
      }
    }
    const lease = beginWrite();
    if (!lease) return;
    if (!operation && normalized !== undefined) {
      const identity = JSON.stringify([
        'settings',
        moduleSlug,
        expectedRevision,
        normalized
      ]);
      operation = {
        slug: moduleSlug,
        settings: normalized,
        snapshot: initialSettings,
        visibility,
        revision: expectedRevision,
        identity,
        key: lease.keyFor(identity),
        opts: { ...apiOpts },
        invalidated: false
      };
      pendingWrite.current = operation;
    }
    if (!operation) {
      await lease.finish();
      return;
    }

    savingRef.current = true;
    setIsSaving(true);

    try {
      const result = await updateModuleSettings(
        operation.slug,
        operation.settings,
        operation.revision,
        operation.key,
        operation.opts
      );
      // A malformed settings snapshot cannot be a confirmed owner receipt.
      parseSettingsObject(result.settings);
      lease.confirmKey(operation.identity);
      lease.acknowledge(operation.slug, result.revision);
      const context = currentContext.current;
      if (
        !mountedRef.current ||
        operation.invalidated ||
        !context.open ||
        !matchesSettingsContext(
          operation,
          context.moduleSlug,
          context.initialSettings,
          context.visibility,
          context.expectedRevision,
          context.apiOpts
        )
      )
        return;
      toast.success(
        `Settings updated for ${operation.slug} (rev ${result.revision})`
      );
      pendingWrite.current = null;
      onSaved?.(operation.slug, result.settings, result.revision);
      onOpenChange(false);
    } catch (err) {
      const context = currentContext.current;
      if (
        !mountedRef.current ||
        operation.invalidated ||
        !context.open ||
        !matchesSettingsContext(
          operation,
          context.moduleSlug,
          context.initialSettings,
          context.visibility,
          context.expectedRevision,
          context.apiOpts
        )
      )
        return;
      const msg =
        err instanceof Error ? err.message : 'Failed to update settings';
      // Transport failure is not proof that the owner did not commit.
      setWriteUnconfirmed(true);
      toast.error(msg);
    } finally {
      await lease.finish();
      savingRef.current = false;
      if (mountedRef.current) setIsSaving(false);
    }
  };

  return (
    <Dialog
      open={open && !visibilityChanged}
      onOpenChange={(nextOpen) => {
        if (!savingRef.current) onOpenChange(nextOpen);
      }}
    >
      <DialogContent className='sm:max-w-lg'>
        <DialogHeader>
          <div className='mr-6 flex items-center justify-between gap-2'>
            <DialogTitle className='text-base'>
              Configure Settings: {moduleSlug}
            </DialogTitle>
            <Badge variant='outline' className='font-mono text-xs'>
              Rev #{expectedRevision}
            </Badge>
          </div>
          <DialogDescription className='text-xs'>
            Modify tenant-scoped module configuration. Settings are validated
            and saved atomically with CAS revision checks.
          </DialogDescription>
        </DialogHeader>

        <div className='space-y-3 py-2'>
          <Fragment key={JSON.stringify([moduleSlug, initialSettings, open])}>
            {!settingsFields &&
              settingsChoices(settingsText, visibleSchema).map(
                ({ key, description, options, value }) => (
                  <div key={key} className='space-y-1'>
                    <label
                      htmlFor={`setting-${key}`}
                      className='text-sm font-medium'
                    >
                      {key}
                    </label>
                    {description && (
                      <p className='text-muted-foreground text-xs'>
                        {description}
                      </p>
                    )}
                    <Select
                      value={value}
                      disabled={isSaving || lockedDraft}
                      onValueChange={(next) => {
                        if (!options.includes(next)) return;
                        setSettingsText(
                          mergeSettingsJson(settingsText, { [key]: next })
                        );
                        setJsonError(null);
                      }}
                    >
                      <SelectTrigger id={`setting-${key}`}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        {options.map((option) => (
                          <SelectItem key={option} value={option}>
                            {option}
                          </SelectItem>
                        ))}
                      </SelectContent>
                    </Select>
                  </div>
                )
              )}
            {localePrefixSetting && (
              <div className='flex items-center justify-between gap-3'>
                <Label htmlFor='hide-storefront-locale-prefix'>
                  {locale.startsWith('ru')
                    ? 'Скрывать код языка в адресах витрины'
                    : 'Hide language codes in storefront URLs'}
                </Label>
                <Switch
                  id='hide-storefront-locale-prefix'
                  checked={hideLocalePrefix === true}
                  disabled={
                    hideLocalePrefix === undefined || isSaving || lockedDraft
                  }
                  onCheckedChange={(value) => {
                    setSettingsText(
                      mergeSettingsJson(settingsText, {
                        [localePrefixKey]: value
                      })
                    );
                    setJsonError(null);
                  }}
                />
              </div>
            )}
            {settingsStringInputs(
              settingsText,
              visibleSchema,
              moduleSlug === 'pages' ? ['storefront_home_page_id'] : []
            ).map(({ key, description, value }) => (
              <div key={key} className='space-y-1'>
                <Label htmlFor={`setting-${key}`}>
                  {key === 'storefront_home_page_id' && homeSettingLabel
                    ? t(homeSettingLabel)
                    : key}
                </Label>
                {description && (
                  <p className='text-muted-foreground text-xs'>{description}</p>
                )}
                <Input
                  id={`setting-${key}`}
                  value={value}
                  disabled={isSaving || lockedDraft}
                  onChange={(event) => {
                    setSettingsText(
                      mergeSettingsJson(settingsText, {
                        [key]: event.currentTarget.value
                      })
                    );
                    setJsonError(null);
                  }}
                />
              </div>
            ))}
            {[settingsFields, settingsExtension].map((render, index) => (
              <Fragment key={index}>
                {render?.({
                  settingsText,
                  onSettingsTextChange: setSettingsText,
                  onFieldValidityChange: (field, valid) => {
                    setInvalidFields((current) => {
                      if (current.has(field) === !valid) return current;
                      const next = new Set(current);
                      if (valid) next.delete(field);
                      else next.add(field);
                      return next;
                    });
                  },
                  disabled: isSaving || lockedDraft,
                  visibleSettingKeys: visibleSchema.map((field) => field.key)
                })}
              </Fragment>
            ))}
          </Fragment>

          <div className='flex items-center justify-between'>
            <label className='text-muted-foreground text-xs font-medium'>
              Configuration JSON
            </label>
            <Button
              type='button'
              variant='ghost'
              size='sm'
              onClick={handleFormatJson}
              disabled={isSaving || lockedDraft || hasInvalidFields}
              className='h-6 px-2 text-[11px]'
            >
              Format JSON
            </Button>
          </div>

          <Textarea
            value={settingsText}
            onChange={(e) => {
              const value = e.target.value;
              setSettingsText(value);
              setJsonError(null);
            }}
            rows={10}
            className='font-mono text-xs'
            disabled={isSaving || lockedDraft || hasInvalidFields}
          />

          {jsonError && (
            <p className='text-destructive text-xs font-medium'>{jsonError}</p>
          )}
          {lockedDraft && (
            <p role='alert' className='text-destructive text-xs font-medium'>
              {t('settings.writeUnconfirmed')}
            </p>
          )}
        </div>

        <DialogFooter className='gap-2 sm:gap-0'>
          <Button
            type='button'
            variant='outline'
            size='sm'
            onClick={() => onOpenChange(false)}
            disabled={isSaving}
          >
            Cancel
          </Button>
          <Button
            type='button'
            variant='default'
            size='sm'
            onClick={handleSave}
            disabled={
              isSaving || writeBlocked || contextChanged || hasInvalidFields
            }
          >
            {isSaving ? 'Saving...' : 'Save Settings'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
