<script lang="ts">
  // Global unified icon component backed by Phosphor Duotone & crisp UI paths (see ../icons/phosphor.ts).
  // Decorative by default; pass `label` when the icon alone conveys meaning.
  import { ICONS, type IconName } from '../icons/phosphor';
  export let name: IconName | string = 'package';
  export let size = 18;
  export let label = '';
  export let className = '';
  $: body = ICONS[name] ?? ICONS.package;
</script>

<svg
  class={`ico ${className}`.trim()}
  viewBox="0 0 256 256"
  width={size}
  height={size}
  fill="currentColor"
  role={label ? 'img' : undefined}
  aria-label={label || undefined}
  aria-hidden={label ? undefined : 'true'}
>
  {@html body}
</svg>

<style>
  .ico {
    flex: none;
    display: inline-block;
    vertical-align: middle;
  }
</style>
