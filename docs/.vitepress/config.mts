import { defineConfig } from 'vitepress'
import { extendMarkdown } from './markdown'

const repository = 'https://github.com/payroof/roofer'
const site = 'https://payroof.github.io/roofer/'

export default defineConfig({
  title: 'Roofer',
  description: 'Run the whole Payroof stack on your machine with one command, and test it end to end.',
  lang: 'en',
  base: '/roofer/',
  cleanUrls: true,
  lastUpdated: true,
  sitemap: { hostname: site },
  head: [
    ['link', { rel: 'icon', href: '/roofer/logo.svg' }],
    ['meta', { property: 'og:type', content: 'website' }],
    ['meta', { property: 'og:site_name', content: 'Roofer' }],
  ],
  transformPageData(page) {
    const path = page.relativePath.replace(/(^|\/)index\.md$/, '$1').replace(/\.md$/, '')
    page.frontmatter.head ??= []
    page.frontmatter.head.push(
      ['link', { rel: 'canonical', href: site + path }],
      ['meta', { property: 'og:title', content: page.title }],
      ['meta', { property: 'og:description', content: page.description }],
    )
  },
  markdown: { config: extendMarkdown(repository) },
  themeConfig: {
    logo: '/logo.svg',
    outline: [2, 3],
    search: { provider: 'local' },
    nav: [
      { text: 'Guide', link: '/getting-started', activeMatch: '/(getting-started|workspace|ios|troubleshooting)' },
      { text: 'Commands', link: '/commands' },
      { text: 'Tests', link: '/e2e' },
      {
        text: 'Projects',
        items: [
          { text: 'Payroof', link: 'https://payroof.github.io/payroof/' },
          { text: 'Stor', link: 'https://payroof.github.io/stor/' },
          { text: 'Wallet', link: 'https://payroof.github.io/wallet/' },
        ],
      },
    ],
    sidebar: [
      {
        text: 'Run the stack',
        items: [
          { text: 'Getting started', link: '/getting-started' },
          { text: 'Workspace', link: '/workspace' },
          { text: 'Wallet on an iPhone', link: '/ios' },
          { text: 'Troubleshooting', link: '/troubleshooting' },
        ],
      },
      {
        text: 'Look it up',
        items: [
          { text: 'Commands', link: '/commands' },
          { text: 'Environment variables', link: '/environment' },
        ],
      },
      {
        text: 'Test it',
        items: [
          { text: 'End-to-end tests', link: '/e2e' },
        ],
      },
      {
        text: 'Contribute',
        items: [
          { text: 'Changelog', link: '/changelog' },
        ],
      },
    ],
    socialLinks: [{ icon: 'github', link: repository }],
    editLink: { pattern: `${repository}/edit/main/docs/:path`, text: 'Edit this page' },
  },
})
