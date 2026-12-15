"use client";

import * as React from "react";
import { useTranslations } from "@rustok/next-fluent/client";
import {
  clampPage,
  normalizePageSizeOptions,
  paginationItems,
  parsePageNumber,
  type PaginationMode,
} from "@rustok/ui-grid";

import { Button } from "@/shared/ui/shadcn/button";

interface PagerOptions {
  disabled?: boolean;
  ariaLabel?: string;
  previousLabel?: React.ReactNode;
  nextLabel?: React.ReactNode;
  className?: string;
}

export interface NumberedGridPagination extends PagerOptions {
  mode: "paged";
  page: number;
  pageCount: number;
  onPageChange: (page: number) => void;
  rangeLabel?: React.ReactNode;
  pageSize?: number;
  pageSizeOptions?: readonly number[];
  onPageSizeChange?: (size: number) => void;
  onModeChange?: (mode: PaginationMode) => void;
}

export interface CursorGridPagination extends PagerOptions {
  mode: "cursor";
  onPrevious?: () => void;
  onNext?: () => void;
}

interface InfiniteGridPagination extends PagerOptions {
  mode: "infinite";
  rangeLabel: React.ReactNode;
  onModeChange: (mode: PaginationMode) => void;
  onLoadPrevious?: () => void;
  onLoadMore?: () => void;
}

export type GridPaginationProps =
  NumberedGridPagination | CursorGridPagination | InfiniteGridPagination;

export function GridPagination(props: GridPaginationProps) {
  const t = useTranslations("data-table");
  const { disabled, ariaLabel, previousLabel, nextLabel, className } = props;
  const [draft, setDraft] = React.useState<{ page: number; value: string }>();
  const [invalid, setInvalid] = React.useState(false);
  const classes = ["flex flex-wrap items-center gap-2 p-1 text-xs", className]
    .filter(Boolean)
    .join(" ");

  if (props.mode === "cursor") {
    return (
      <nav className={classes} aria-label={ariaLabel ?? t("pagination")}>
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={props.onPrevious}
          disabled={disabled || !props.onPrevious}
        >
          {previousLabel ?? t("previous-page")}
        </Button>
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={props.onNext}
          disabled={disabled || !props.onNext}
        >
          {nextLabel ?? t("next-page")}
        </Button>
      </nav>
    );
  }

  const modeChange = props.onModeChange;
  const modePicker = modeChange && (
    <select
      className="border-input bg-background h-8 rounded-md border px-1.5"
      aria-label={t("pagination-mode")}
      value={props.mode}
      disabled={disabled}
      onChange={(event) =>
        modeChange(event.target.value === "infinite" ? "infinite" : "paged")
      }
    >
      <option value="paged">{t("paged-mode")}</option>
      <option value="infinite">{t("infinite-mode")}</option>
    </select>
  );

  if (props.mode === "infinite") {
    return (
      <nav className={classes} aria-label={ariaLabel ?? t("pagination")}>
        <span className="text-muted-foreground mr-auto" aria-live="polite">
          {props.rangeLabel}
        </span>
        {modePicker}
        {props.onLoadPrevious && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={props.onLoadPrevious}
            disabled={disabled}
          >
            {t("load-previous")}
          </Button>
        )}
        {props.onLoadMore && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={props.onLoadMore}
            disabled={disabled}
          >
            {t("load-more")}
          </Button>
        )}
      </nav>
    );
  }

  const {
    pageCount,
    onPageChange,
    rangeLabel,
    pageSize,
    pageSizeOptions,
    onPageSizeChange,
  } = props;
  const total =
    Number.isSafeInteger(pageCount) && pageCount > 0 ? pageCount : 1;
  const page = clampPage(props.page, total, 1);
  const draftValue = draft?.page === page ? draft.value : "";
  const requestPage = (target: number) => {
    setDraft(undefined);
    setInvalid(false);
    if (target !== page) onPageChange(target);
  };
  const jump = () => {
    const target = parsePageNumber(draftValue, total);
    if (target === null) {
      setInvalid(true);
      return;
    }
    requestPage(target);
  };

  return (
    <nav className={classes} aria-label={ariaLabel ?? t("pagination")}>
      {rangeLabel != null && (
        <span className="text-muted-foreground mr-auto" aria-live="polite">
          {rangeLabel}
        </span>
      )}
      {modePicker}
      {pageSize !== undefined && onPageSizeChange && (
        <label className="flex items-center gap-1.5">
          {t("rows-per-page")}
          <select
            className="border-input bg-background h-8 rounded-md border px-1.5"
            value={pageSize}
            disabled={disabled}
            onChange={(event) => onPageSizeChange(Number(event.target.value))}
          >
            {normalizePageSizeOptions(pageSizeOptions, pageSize).map((size) => (
              <option key={size} value={size}>
                {size}
              </option>
            ))}
          </select>
        </label>
      )}
      <span aria-live="polite">{t("page-of", { page, pages: total })}</span>
      {total > 1 && (
        <>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={disabled || page <= 1}
            onClick={() => requestPage(page - 1)}
          >
            {previousLabel ?? t("previous-page")}
          </Button>
          {paginationItems(page, total).map((item, index) =>
            item === null ? (
              <span key={`gap-${index}`} aria-hidden="true">
                …
              </span>
            ) : (
              <Button
                key={item}
                type="button"
                variant={item === page ? "secondary" : "ghost"}
                size="sm"
                className="min-w-8 px-1"
                aria-current={item === page ? "page" : undefined}
                aria-label={t("page-number", { page: item })}
                disabled={disabled}
                onClick={() => requestPage(item)}
              >
                {item}
              </Button>
            ),
          )}
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={disabled || page >= total}
            onClick={() => requestPage(page + 1)}
          >
            {nextLabel ?? t("next-page")}
          </Button>
          <div className="flex flex-wrap items-center gap-1.5">
            <label className="flex items-center gap-1.5">
              <span className="sr-only">{t("page-jump-label")}</span>
              <input
                className="border-input bg-background h-8 w-16 rounded-md border px-1.5"
                inputMode="numeric"
                placeholder={String(page)}
                value={draftValue}
                disabled={disabled}
                aria-invalid={(invalid && draft?.page === page) || undefined}
                onChange={(event) => {
                  setDraft({ page, value: event.target.value });
                  setInvalid(false);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter") {
                    event.preventDefault();
                    jump();
                  }
                }}
              />
            </label>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={disabled || draftValue.trim() === ""}
              onClick={jump}
            >
              {t("page-jump")}
            </Button>
            {invalid && draft?.page === page && (
              <span role="alert">{t("page-jump-error", { pages: total })}</span>
            )}
          </div>
        </>
      )}
    </nav>
  );
}
