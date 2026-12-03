/** Shared Quartus compile-stage identity (color class + short name) used by the
 * Quartus view and the menu-bar popover. Colors live in styles.css (--stage-*). */
export function stageClass(id: string): string {
  return ['map', 'fit', 'asm', 'sta', 'eda', 'cdb'].includes(id) ? `stage-${id}` : 'stage-other';
}

export function stageShortName(id: string, fallback: string): string {
  switch (id) {
    case 'map': return 'Synthesis';
    case 'fit': return 'Fitter';
    case 'asm': return 'Assembler';
    case 'sta': return 'Timing (STA)';
    case 'eda': return 'EDA';
    case 'cdb': return 'MIF Update';
    default: return fallback;
  }
}

/** Busy-core level: green < 25% < blue < 50% < yellow < 75% < red.
 * Mirrors `level_color` in src-tauri/src/tray_badge.rs (tray icon badge). */
export type CoreLevel = 'green' | 'blue' | 'yellow' | 'red';
export function coreLevel(used: number, total: number): CoreLevel {
  const f = total > 0 ? used / total : 0;
  return f < 0.25 ? 'green' : f < 0.5 ? 'blue' : f < 0.75 ? 'yellow' : 'red';
}
