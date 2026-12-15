"use client";

import * as React from "react";
import { useTranslations } from "@rustok/next-fluent/client";
import { encodeCsv } from "@rustok/ui-grid";

import { Button } from "@/shared/ui/shadcn/button";

export type GridSelection =
  | { scope: "rows"; ids: readonly string[] }
  | { scope: "filtered"; filterKey: string; excludedIds: readonly string[] };

interface BulkActions {
  renderActions?: (selection: GridSelection) => React.ReactNode;
}

export type GridBulkOptions<T> =
  | (BulkActions & {
      mode: "local";
      filterKey?: string;
      csv?: {
        filename: string;
        columns: readonly {
          id: string;
          header: string;
          value: (row: T) => string;
        }[];
      };
    })
  | (BulkActions & {
      mode: "server";
      filterKey: string;
      filteredCount: number;
      exportCsv?: (selection: GridSelection) => void | Promise<void>;
    });

const emptySelection: GridSelection = { scope: "rows", ids: [] };

export function useGridBulkSelection<T>(
  options: GridBulkOptions<T> | undefined,
  pageRows: readonly T[],
  completeRows: readonly T[],
  rowKey: ((row: T) => React.Key) | undefined,
  visibleColumnIds: readonly string[],
) {
  const [saved, setSaved] = React.useState<{
    key: string;
    selection: GridSelection;
  }>();
  const key =
    options && rowKey
      ? JSON.stringify([options.mode, options.filterKey])
      : undefined;
  React.useLayoutEffect(() => {
    setSaved((previous) => (previous?.key === key ? previous : undefined));
  }, [key]);
  React.useLayoutEffect(() => {
    if (
      !rowKey ||
      options?.mode !== "local" ||
      saved?.key !== key ||
      saved?.selection.scope !== "rows" ||
      !saved.selection.ids.length
    ) {
      return;
    }
    const available = new Set(completeRows.map((row) => String(rowKey(row))));
    const ids = saved.selection.ids.filter((id) => available.has(id));
    if (ids.length !== saved.selection.ids.length) {
      setSaved((current) =>
        current === saved
          ? { ...saved, selection: { scope: "rows", ids } }
          : current,
      );
    }
  }, [completeRows, key, options?.mode, rowKey, saved]);
  if (!options || !rowKey || key === undefined) return;
  const idOf = (row: T) => String(rowKey(row));
  const byId = new Map(completeRows.map((row) => [idOf(row), row]));
  const pageIds = [...new Set(pageRows.map(idOf))];
  const filteredCount =
    options.mode === "server" ? options.filteredCount : byId.size;
  const previous =
    saved?.key === key ? (saved?.selection ?? emptySelection) : emptySelection;
  const selection: GridSelection =
    previous.scope === "rows" && options.mode === "local"
      ? { scope: "rows", ids: previous.ids.filter((id) => byId.has(id)) }
      : previous;
  const selected = new Set(
    selection.scope === "filtered" ? selection.excludedIds : selection.ids,
  );
  const isSelected = (id: string) =>
    selection.scope === "filtered" ? !selected.has(id) : selected.has(id);
  const selectedCount =
    selection.scope === "filtered"
      ? Math.max(0, filteredCount - selected.size)
      : selected.size;
  const persist = (next: GridSelection) => setSaved({ key, selection: next });

  function toggleRows(ids: readonly string[], add: boolean) {
    const next = new Set(selected);
    for (const id of ids) {
      if (selection.scope === "filtered" ? !add : add) next.add(id);
      else next.delete(id);
    }
    persist(
      selection.scope === "filtered"
        ? { ...selection, excludedIds: [...next] }
        : { scope: "rows", ids: [...next] },
    );
  }

  const csv = options.mode === "local" ? options.csv : undefined;
  const exportColumns = csv
    ? visibleColumnIds.flatMap(
        (id) => csv.columns.find((column) => column.id === id) ?? [],
      )
    : [];
  function exportLocal() {
    if (!csv) return;
    const rows = [...byId].flatMap(([id, row]) =>
      selectedCount === 0 || isSelected(id)
        ? [exportColumns.map((column) => column.value(row))]
        : [],
    );
    const bytes = encodeCsv(
      exportColumns.map((column) => column.header),
      rows,
    );
    const url = URL.createObjectURL(
      new Blob(["\uFEFF", bytes], { type: "text/csv;charset=utf-8" }),
    );
    const link = document.createElement("a");
    link.href = url;
    link.download = csv.filename;
    document.body.append(link);
    link.click();
    link.remove();
    window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  return {
    idOf,
    isSelected,
    toggleRow: (id: string) => toggleRows([id], !isSelected(id)),
    pageSelected: pageIds.length > 0 && pageIds.every(isSelected),
    pagePartlySelected: pageIds.some(isSelected) && !pageIds.every(isSelected),
    canSelectPage: pageIds.length > 0,
    togglePage: () => toggleRows(pageIds, !pageIds.every(isSelected)),
    filteredCount,
    selectedCount,
    selectFiltered: () =>
      persist(
        options.mode === "local"
          ? { scope: "rows", ids: [...byId.keys()] }
          : {
              scope: "filtered",
              filterKey: options.filterKey,
              excludedIds: [],
            },
      ),
    clear: () => persist(emptySelection),
    exportCsv:
      options.mode === "server"
        ? options.exportCsv &&
          (() =>
            options.exportCsv?.(
              selectedCount > 0
                ? selection
                : {
                    scope: "filtered",
                    filterKey: options.filterKey,
                    excludedIds: [],
                  },
            ))
        : exportColumns.length
          ? exportLocal
          : undefined,
    actions:
      options.renderActions && selectedCount > 0
        ? options.renderActions(selection)
        : null,
  };
}

type BulkModel<T> = NonNullable<ReturnType<typeof useGridBulkSelection<T>>>;

export function GridBulkActions<T>({ model }: { model: BulkModel<T> }) {
  const t = useTranslations("data-table");
  const inFlight = React.useRef(false);
  const [busy, setBusy] = React.useState(false);
  const [failed, setFailed] = React.useState(false);
  const requestExport = async () => {
    if (!model.exportCsv || inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setFailed(false);
    try {
      await model.exportCsv();
    } catch {
      setFailed(true);
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-wrap items-center gap-2">
      <Button
        type="button"
        size="sm"
        variant="outline"
        disabled={busy || !model.canSelectPage || model.pageSelected}
        onClick={model.togglePage}
      >
        {t("select-page")}
      </Button>
      <Button
        type="button"
        size="sm"
        variant="outline"
        disabled={busy || model.filteredCount <= model.selectedCount}
        onClick={model.selectFiltered}
      >
        {t("select-filtered", { total: model.filteredCount })}
      </Button>
      {model.selectedCount > 0 && (
        <>
          <span aria-live="polite">
            {t("selected-rows", { total: model.selectedCount })}
          </span>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={model.clear}
          >
            {t("clear-selection")}
          </Button>
          {model.actions}
        </>
      )}
      {model.exportCsv && model.filteredCount > 0 && (
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={requestExport}
        >
          {t(model.selectedCount > 0 ? "export-selection-csv" : "export-csv")}
        </Button>
      )}
      {failed && <span role="alert">{t("bulk-error")}</span>}
    </div>
  );
}

export function GridSelectionCheckbox({
  checked,
  mixed,
  label,
  onChange,
  disabled,
}: {
  checked: boolean;
  mixed?: boolean;
  label: string;
  onChange: () => void;
  disabled?: boolean;
}) {
  return (
    <input
      type="checkbox"
      aria-label={label}
      checked={checked}
      disabled={disabled}
      ref={(element) => {
        if (element) element.indeterminate = !!mixed;
      }}
      onChange={onChange}
    />
  );
}
