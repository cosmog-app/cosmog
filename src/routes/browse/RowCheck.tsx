import { createEffect } from "solid-js";

// Tick box of a list row or the header. The label around it only makes the target larger.
export function RowCheck(props: {
  label: string;
  checked: boolean;
  partial?: boolean;
  disabled?: boolean;
  onToggle: () => void;
}) {
  return (
    <label class="obj-check" onClick={(e) => e.stopPropagation()}>
      <input ref={(el) => createEffect(() => { el.indeterminate = !!props.partial; })}
             type="checkbox" class="obj-checkbox" aria-label={props.label}
             checked={props.checked} disabled={props.disabled}
             onChange={() => props.onToggle()} />
    </label>
  );
}
