<script lang="ts">
  import { Icon } from '@ui';
  import type { ConnectionKind } from './types';
  // Card/reader/device glyph via unified @ui Icon library.
  export let kind: ConnectionKind | null | undefined = null;
  export let size = 18;
</script>

<Icon name={kind === 'card_reader' ? 'sd-card' : 'handheld'} {size} />
