const HEADER = ["Module slug", "UI surfaces", "FFA status", "FBA status", "Structural shape", "Source plan"];

function tableCells(line) {
  return line.trim().split("|").slice(1, -1).map((cell) => cell.trim());
}

// Other registry tables link the same owner plans, but do not carry UI readiness.
export function parseFfaReadinessRows(registry) {
  const lines = registry.split(/\r?\n/);
  const header = lines.findIndex((line) => {
    const cells = tableCells(line);
    return cells.length === HEADER.length && cells.every((cell, index) => cell === HEADER[index]);
  });
  if (header < 0) return [];

  const rows = [];
  for (const line of lines.slice(header + 2)) {
    if (!line.trim().startsWith("|")) break;
    const [slug, uiSurfaces, ffa, fba, shape, plan] = tableCells(line);
    if (!slug?.startsWith("`")) continue;
    const unquote = (cell) => cell?.replace(/`/g, "");
    rows.push({
      moduleSlug: unquote(slug),
      uiSurfaces: unquote(uiSurfaces) ?? "",
      ffaStatus: unquote(ffa),
      fbaStatus: unquote(fba),
      structuralShape: unquote(shape),
      sourcePlanPath: plan?.match(/(crates\/[^`) ]+\/docs\/implementation-plan\.md)/)?.[1],
    });
  }
  return rows;
}
