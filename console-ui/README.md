# Bulletin Chain Console UI

> [!WARNING]
> This is a reference implementation provided for research, experimentation, and developer education. This code has not been fully audited. It is actively under development and may contain bugs, vulnerabilities, or incomplete features. It is not recommended for production use without independent review. Use at your own risk.

[![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue.svg)](../LICENSE)
[![Status: experimental](https://img.shields.io/badge/status-experimental-yellow.svg)](#)

> Part of the [Polkadot Bulletin Chain](https://github.com/paritytech/polkadot-bulletin-chain).

A web-based console for interacting with the Polkadot Bulletin Chain. Upload and download data, manage authorizations, and explore blocks.

## Features

- **Wallet Connection**: Connect Polkadot.js, Talisman, SubWallet, PolkaGate, or other browser wallets
- **Data Upload**: Store data on-chain with configurable CID formats (hash algorithm, codec)
- **Data Download**: Retrieve data by CID via IPFS gateway
- **Authorization Management**: View account and preimage authorizations
- **Block Explorer**: Browse recent blocks and transactions
- **Live Feed**: Watch data being stored as blocks finalize, with the uploading account, CID and size, and the content shown by type: images, video and audio players, PDFs, text and JSON, archive and directory listings, and chunked files grouped under their manifest
- **Network Selection**: Connect to local dev, Westend, or Polkadot networks

## Prerequisites

- Node.js 22+ or Bun
- A running Bulletin Chain node (for local development)
- A browser wallet extension (Polkadot.js, Talisman, PolkaGate, etc.)

## Getting Started

### Build the SDK First

The console-ui depends on `@parity/bulletin-sdk`. Build it before running the UI:

```bash
cd sdk/typescript
npm install
npm run build
```

### Install Dependencies

```bash
cd console-ui
npm install
```

### Development

```bash
npm run dev
```

Open http://localhost:5173 in your browser.

### Build for Production

```bash
npm run build
npm run preview
```

## Connecting to a Node

### Local Development

1. Start a local console-ui:
   ```bash
   cd console-ui && just dev
   ```

2. The UI will auto-connect to `ws://localhost:10000`

### Westend Testnet

Select "Bulletin Westend" from the network dropdown. The UI connects to `wss://bulletin-westend-rpc.polkadot.io`.

### Polkadot Mainnet

Select "Bulletin Polkadot" from the network dropdown. The UI connects to `wss://bulletin-rpc.polkadot.io`.

### Paseo Testnet

Select "Products Devnet" from the network dropdown. The UI connects to `wss://bullet.sik.rocks`.

## IPFS Gateway

For downloading data, configure the IPFS gateway URL:

- **Local**: `http://127.0.0.1:8283` (default for local node with `--ipfs-server`)
- **Public**: Configure based on your deployment

## Regenerating PAPI Descriptors

If the chain runtime changes, regenerate the TypeScript descriptors:

```bash
# Start a local node first
npm run papi:generate

# Or update existing descriptors
npm run papi:update
```

## Project Structure

```
console-ui/
├── src/
│   ├── main.tsx           # Entry point
│   ├── App.tsx            # Router and layout
│   ├── state/             # RxJS state management
│   │   ├── chain.state.ts # Chain connection
│   │   ├── wallet.state.ts# Wallet integration
│   │   └── storage.state.ts# Storage queries
│   ├── pages/             # Route pages
│   ├── components/        # Reusable components
│   ├── lib/               # Utilities (CID, IPFS)
│   └── utils/             # Helpers (formatting)
├── .papi/                 # PAPI descriptors
└── public/                # Static assets
```

## SDK Documentation

The console-ui includes the Bulletin SDK documentation. To build and view the docs locally:

### Quick Setup (generates docs for console-ui)

```bash
# Install mdbook if not already installed
cargo install mdbook

# From console-ui directory, build docs into public/docs/
npm run build:docs

# Start dev server - docs available at http://localhost:5173/docs/
npm run dev
```

### Standalone Documentation Server

To serve just the documentation:

```bash
cd docs/book
mdbook serve --open
```

This opens the SDK book at http://localhost:3000 with guides on:
- Authorization concepts
- Storage and chunking
- CID configuration
- TypeScript and Rust SDK usage

## Tech Stack

- **React 19** + TypeScript
- **Vite** for bundling
- **Tailwind CSS v4** for styling
- **Radix UI** for accessible components
- **RxJS** + @react-rxjs for state management
- **polkadot-api** for chain interaction
- **@parity/bulletin-sdk** for CID calculation and storage operations

## Contributing

See [CONTRIBUTING.md](../CONTRIBUTING.md) for contribution guidelines.

## Security

See the [root README](../README.md#security) for security notices and responsible deployment guidance.

For Parity's security disclosure process and Bug Bounty program, visit: https://parity.io/bug-bounty

## License

GPL-3.0-only
