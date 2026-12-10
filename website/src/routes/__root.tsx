import { createRootRoute, HeadContent, Outlet, Scripts } from '@tanstack/react-router';
import * as React from 'react';
import appCss from '@/styles/app.css?url';
import { RootProvider } from 'fumadocs-ui/provider/tanstack';
import { Databuddy } from '@databuddy/sdk/react';

export const Route = createRootRoute({
  head: () => ({
    meta: [
      {
        charSet: 'utf-8',
      },
      {
        name: 'viewport',
        content: 'width=device-width, initial-scale=1',
      },
      {
        title: 'Termy — A fast, native terminal',
      },
    ],
    links: [
      { rel: 'stylesheet', href: appCss },
      { rel: 'icon', type: 'image/svg+xml', href: '/termy-icon.svg' },
      { rel: 'icon', type: 'image/png', sizes: '512x512', href: '/termy-icon.png' },
      { rel: 'apple-touch-icon', href: '/apple-touch-icon.png' },
      { rel: 'preconnect', href: 'https://fonts.googleapis.com' },
      { rel: 'preconnect', href: 'https://fonts.gstatic.com', crossOrigin: 'anonymous' },
      {
        rel: 'stylesheet',
        href: 'https://fonts.googleapis.com/css2?family=Inter:wght@400;500&family=JetBrains+Mono:wght@400;500&family=Reenie+Beanie&display=swap',
      },
    ],
  }),
  component: RootComponent,
});

function RootComponent() {
  return (
    <html suppressHydrationWarning>
      <head>
        <HeadContent />
        <script src="https://app.kobbe.io/tracker.js" data-token="ad1a0a84.blfbK8WkKb4KRhUaQI-88XBpfjTYF7DB" defer />
        <script
          defer
          src="https://static.usenotra.com/notra.38dff149c32f.js"
          data-key="nwk.4e1ccd9a-5cfd-4671-b7bd-80ac8c156ae1.6a7082b9-568f-4b37-b12a-46db065aa383.d7b449eb5ff688b4aa134574545db3a8"
          data-api="https://ingest.usenotra.com/api/collect"
          integrity="sha384-tuPh/QpLB+DZegurZV7T1+Rdz3dxdw9x4SWHClZ3RXZ7UyuMp+0SUAm6b2xP00Cu"
          crossOrigin="anonymous"
        />
      </head>
      <body className="flex min-h-screen flex-col">
        <Databuddy clientId='e1f706f1-7956-482d-9b32-3748354abd8a' trackOutgoingLinks={true} />
        <RootProvider
          search={{ options: { type: 'static', api: '/api/search.json' } }}
          theme={{
            attribute: 'class',
            defaultTheme: 'light',
            themes: ['light', 'dark'],
            enableSystem: false,
          }}
        >
          <Outlet />
        </RootProvider>
        <Scripts />
      </body>
    </html>
  );
}
