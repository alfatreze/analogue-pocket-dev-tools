<script lang="ts">
  export let size = 34;
  export let className = '';
</script>

<svg
  xmlns="http://www.w3.org/2000/svg"
  width={size}
  height={size}
  viewBox="0 0 512 512"
  class={`ui-brand-mark ${className}`.trim()}
  aria-hidden="true"
>
  <rect x="20" y="20" width="472" height="472" rx="108" fill="#111316" />
  <rect x="24" y="24" width="464" height="464" rx="104" fill="none" stroke="#282d34" stroke-width="6" />
  <rect x="84" y="68" width="344" height="214" rx="26" fill="#07090b" stroke="#2d333b" stroke-width="6" />
  <rect x="102" y="84" width="308" height="182" rx="14" fill="#0d1310" stroke="#1e2a23" stroke-width="3" />
  <path d="M174 134 L140 175 L174 216" fill="none" stroke="#c1f0ad" stroke-width="20" stroke-linecap="round" stroke-linejoin="round" />
  <path d="M338 134 L372 175 L338 216" fill="none" stroke="#c1f0ad" stroke-width="20" stroke-linecap="round" stroke-linejoin="round" />
  <rect x="218" y="137" width="30" height="30" rx="6" fill="#c1f0ad" />
  <rect x="264" y="137" width="30" height="30" rx="6" fill="#669c83" />
  <rect x="218" y="183" width="30" height="30" rx="6" fill="#669c83" />
  <rect x="264" y="183" width="30" height="30" rx="6" fill="#c1f0ad" />
  <rect x="148" y="320" width="28" height="84" rx="7" fill="#e4e7ec" />
  <rect x="120" y="348" width="84" height="28" rx="7" fill="#e4e7ec" />
  <circle cx="162" cy="362" r="7" fill="#9ea6b2" />
  <rect x="228" y="422" width="56" height="16" rx="8" fill="#669c83" />
  <circle cx="350" cy="332" r="15" fill="#c1f0ad" />
  <circle cx="382" cy="362" r="15" fill="#d5dae2" />
  <circle cx="318" cy="362" r="15" fill="#d5dae2" />
  <circle cx="350" cy="392" r="15" fill="#d5dae2" />
</svg>

<style>
  .ui-brand-mark {
    display: block;
    flex: none;
  }
</style>
