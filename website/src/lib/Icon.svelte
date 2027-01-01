<script lang="ts" context="module">
  // Lucide outlines (ISC), the same set the desktop app ships in desktop/assets/icons.
  const paths = {
    inbox: 'M22 12h-6l-2 3h-4l-2-3H2M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z',
    active: 'M12 17V3m-6 8 6 6 6-6m1 10H5',
    done: 'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M9 12l2 2 4-4',
    pause: 'M15 4h2a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1h-2a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1M7 4h2a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1',
    play: 'm6 3 14 9-14 9z',
    stop: 'M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2',
    check: 'M20 6 9 17l-5-5',
    down: 'M12 5v14m7-7-7 7-7-7',
    up: 'm5 12 7-7 7 7m-7 7V5',
    right: 'M5 12h14m-7-7 7 7-7 7',
    search: 'M19 11a8 8 0 1 1-16 0 8 8 0 0 1 16 0m2 10-4.3-4.3',
    file: 'M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7ZM14 2v4a2 2 0 0 0 2 2h4',
    archive: 'M10 12v-1m0 7v-2m0-9V6m4-4v4a2 2 0 0 0 2 2h4m-4.500 14H18a2 2 0 0 0 2-2V7l-5-5H6a2 2 0 0 0-2 2v16a2 2 0 0 0 .274 1.01M12 20a2 2 0 1 1-4 0 2 2 0 0 1 4 0',
    audio: 'M17.500 22h.5a2 2 0 0 0 2-2V7l-5-5H6a2 2 0 0 0-2 2v3m10-5v4a2 2 0 0 0 2 2h4M2 19a2 2 0 1 1 4 0v1a2 2 0 1 1-4 0v-4a6 6 0 0 1 12 0v4a2 2 0 1 1-4 0v-1a2 2 0 1 1 4 0'
  };
  export type IconName = keyof typeof paths;
</script>

<script lang="ts">
  export let name: IconName;
  export let size = 18;
</script>

<svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d={paths[name]} /></svg>

<style>
  svg { display: block; flex-shrink: 0; }
</style>
