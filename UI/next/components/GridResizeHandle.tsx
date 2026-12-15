"use client";

import * as React from "react";
import { useTranslations } from "@rustok/next-fluent/client";
import {
  calculateResizedWidth,
  KEYBOARD_RESIZE_STEP,
  stepResizedWidth,
} from "@rustok/ui-grid";

export function GridResizeHandle({
  title,
  width,
  min,
  max,
  onResize,
}: {
  title: string;
  width: number;
  min: number;
  max: number;
  onResize: (width: number) => void;
}) {
  const t = useTranslations("data-table");
  const label = t("resize-column", { column: title });
  const pointer = React.useRef<
    { id: number; x: number; width: number; direction: number } | undefined
  >(undefined);
  const [draft, setDraft] = React.useState<number>();
  if (min === max) return null;

  function cancel() {
    pointer.current = undefined;
    setDraft(undefined);
  }

  return (
    <span
      role="separator"
      aria-label={label}
      aria-orientation="vertical"
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={draft ?? width}
      title={label}
      tabIndex={0}
      className="focus-visible:ring-ring absolute inset-y-0 -end-1 z-10 w-2 cursor-col-resize touch-none select-none focus-visible:ring-2"
      onPointerDown={(event) => {
        if (!event.isPrimary || event.button !== 0 || pointer.current) return;
        event.stopPropagation();
        const handle = event.currentTarget;
        try {
          handle.setPointerCapture(event.pointerId);
        } catch (error) {
          if (!(
            error instanceof DOMException && error.name === "NotFoundError"
          ))
            throw error;
          return;
        }
        if (!handle.hasPointerCapture(event.pointerId)) return;
        pointer.current = {
          id: event.pointerId,
          x: event.clientX,
          width: Math.round(
            handle.closest("th")?.getBoundingClientRect().width || width,
          ),
          direction: getComputedStyle(handle).direction === "rtl" ? -1 : 1,
        };
      }}
      onPointerMove={(event) => {
        const active = pointer.current;
        if (active?.id !== event.pointerId) return;
        setDraft(
          calculateResizedWidth(
            active.width,
            (event.clientX - active.x) * active.direction,
            min,
            max,
          ),
        );
      }}
      onPointerUp={(event) => {
        const active = pointer.current;
        if (active?.id !== event.pointerId) return;
        const delta = (event.clientX - active.x) * active.direction;
        cancel();
        if (delta !== 0)
          onResize(calculateResizedWidth(active.width, delta, min, max));
      }}
      onLostPointerCapture={cancel}
      onPointerCancel={cancel}
      onKeyDown={(event) => {
        let next: number;
        const direction =
          getComputedStyle(event.currentTarget).direction === "rtl" ? -1 : 1;
        switch (event.key) {
          case "ArrowLeft":
            next = stepResizedWidth(
              width,
              -direction * KEYBOARD_RESIZE_STEP,
              min,
              max,
            );
            break;
          case "ArrowRight":
            next = stepResizedWidth(
              width,
              direction * KEYBOARD_RESIZE_STEP,
              min,
              max,
            );
            break;
          case "Home":
            next = min;
            break;
          case "End":
            next = max;
            break;
          default:
            return;
        }
        event.stopPropagation();
        event.preventDefault();
        onResize(next);
      }}
    />
  );
}
