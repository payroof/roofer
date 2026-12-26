<script setup lang="ts">
import { computed, ref } from 'vue'
import { withBase } from 'vitepress'

type Service = 'anvil' | 'payroof' | 'stor' | 'wallet'
type Step = { command: string; title: string; does: Partial<Record<Service, string>> }

const services: { id: Service; name: string; role: string }[] = [
  { id: 'anvil', name: 'Anvil', role: 'test chain' },
  { id: 'payroof', name: 'Payroof', role: 'payments' },
  { id: 'stor', name: 'Stor', role: 'storefronts' },
  { id: 'wallet', name: 'Wallet', role: 'macOS app' },
]
const steps: Step[] = [
  {
    command: 'roofer up',
    title: 'Start everything',
    does: {
      anvil: 'Starts, with test tokens',
      payroof: 'Watches the chain',
      stor: 'Serves your stores',
      wallet: 'Opens, apart from your real one',
    },
  },
  {
    command: 'roofer fund 0x70a3…19bf',
    title: 'Get test money',
    does: { anvil: 'Sends 10 ETH and 1000 of each token', wallet: 'Shows the new balance' },
  },
  {
    command: 'roofer send USDC 25 0x4e07…a2d8',
    title: 'Pay an order',
    does: { anvil: 'Mines the transfer', payroof: 'Reports it as seen', stor: 'Keeps the order waiting' },
  },
  {
    command: 'roofer mine 3',
    title: 'Confirm it',
    does: {
      anvil: 'Adds three blocks',
      payroof: 'Reports it as confirmed',
      stor: 'Delivers the order',
      wallet: 'Finds the money',
    },
  },
  { command: 'roofer down', title: 'Stop', does: {} },
]
const at = ref(0)
const step = computed(() => steps[at.value])
const idle = computed(() => (at.value === steps.length - 1 ? 'Stopped. Its data is kept' : 'Running'))

const paths = [
  ['/getting-started', 'Set it up', 'What you need, how to install it and the first run'],
  ['/commands', 'Look up a command', 'Every command with its options'],
  ['/e2e', 'Test the projects together', 'Purchases, reorgs, deadlines and both kinds of address'],
  ['/ios', 'Try it on an iPhone', 'Signing, pairing and the local network'],
  ['/troubleshooting', 'Fix a problem', 'What an error means and what to do'],
]
</script>

<template>
  <div class="home">
    <header class="home-hero">
      <h1>The whole stack, one command.</h1>
      <p>
        Roofer runs a test chain, Payroof, Stor and the Wallet on your machine, hands you test money,
        and checks that they work together.
      </p>
      <div class="home-actions">
        <a class="home-button primary" :href="withBase('/getting-started')">Set it up</a>
        <a class="home-button" :href="withBase('/commands')">All commands</a>
      </div>
    </header>

    <section class="home-demo" aria-labelledby="demo">
      <h2 id="demo">A purchase, command by command</h2>
      <p>Pick a command to see what each part of the stack does.</p>
      <div class="home-panel run">
        <ol>
          <li v-for="(s, i) in steps" :key="s.command">
            <button type="button" :aria-pressed="i === at" @click="at = i">
              <span>{{ s.title }}</span>
              <code>{{ s.command }}</code>
            </button>
          </li>
        </ol>
        <dl aria-live="polite">
          <div v-for="s in services" :key="s.id" :class="{ busy: step.does[s.id] }">
            <dt>{{ s.name }} <small>{{ s.role }}</small></dt>
            <dd>{{ step.does[s.id] ?? idle }}</dd>
          </div>
        </dl>
      </div>
    </section>

    <nav class="home-paths" aria-label="Documentation">
      <h2>Where to next</h2>
      <ul>
        <li v-for="[link, title, text] in paths" :key="link">
          <a :href="withBase(link)"><strong>{{ title }}</strong><span>{{ text }}</span></a>
        </li>
      </ul>
    </nav>
  </div>
</template>

<style scoped>
.run { display: grid; grid-template-columns: 1fr 1fr; }
ol { padding: 10px; background: var(--vp-c-bg-alt); }
button {
  display: grid;
  gap: 2px;
  width: 100%;
  padding: 11px 14px;
  border-radius: 9px;
  text-align: left;
  transition: background-color 0.15s;
}
button span { font-size: 14px; color: var(--vp-c-text-2); }
button code { overflow-wrap: anywhere; font: 600 14px/1.5 var(--vp-font-family-mono); }
button code::before { content: '$ '; font-weight: 400; color: var(--vp-c-text-3); }
button:hover { background: var(--vp-c-bg-soft); }
button[aria-pressed='true'] { background: var(--vp-c-brand-soft); }
button[aria-pressed='true'] code { color: var(--vp-c-brand-1); }
dl { display: grid; grid-auto-rows: 1fr; border-left: 1px solid var(--vp-c-divider); }
dl div {
  position: relative;
  display: grid;
  align-content: center;
  padding: 14px 24px 14px 52px;
  color: var(--vp-c-text-2);
}
dl div + div { border-top: 1px solid var(--vp-c-divider); }
dl div::before {
  content: '';
  position: absolute;
  top: calc(50% - 5px);
  left: 24px;
  width: 10px;
  height: 10px;
  border: 2px solid var(--vp-c-text-3);
  border-radius: 50%;
  transition: background-color 0.15s, border-color 0.15s;
}
dl .busy { color: var(--vp-c-text-1); }
dl .busy::before { border-color: var(--vp-c-brand-1); background: var(--vp-c-brand-1); }
dt { font-weight: 600; }
dt small { font-size: 14px; font-weight: 400; color: var(--vp-c-text-2); }
@media (max-width: 767px) {
  .run { grid-template-columns: minmax(0, 1fr); }
  dl { border-top: 1px solid var(--vp-c-divider); border-left: 0; }
}
</style>
