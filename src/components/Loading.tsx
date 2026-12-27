/**
 * The two shapes of "still fetching", replacing the bare `Loading…` text.
 *
 * The animated mark is decorative and lives entirely in CSS, so the label stays
 * in the DOM: `.loading` replaces it visually, but a screen reader still reads
 * it and `role="status"` announces it when it appears.
 */

import { useT } from "@/i18n";
import WaterLoader from "./WaterLoader";

/** Inline, for a value that is loading inside a line of existing UI. */
export function Loading({ label }: { label?: string }) {
  const t = useT();
  return (
    <span className="loading" role="status">
      {label ?? t.common.loading}
    </span>
  );
}

/** Centred in the `.pane` it fills — first paint, when there is nothing else to show. */
export function LoadingPane({ label }: { label?: string }) {
  const t = useT();
  return (
    <div className="loading-pane" role="status">
      <WaterLoader size={52} />
      <span className="s m">{label ?? t.common.loading}</span>
    </div>
  );
}
