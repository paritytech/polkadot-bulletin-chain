// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: GPL-3.0-only

import { useEffect } from "react";
import { Routes, Route, Navigate } from "react-router-dom";
import { Subscribe } from "@react-rxjs/core";
import { Header } from "@/components/Header";
import { Dashboard } from "@/pages/Dashboard/Dashboard";
import { Upload } from "@/pages/Upload/Upload";
import { Download } from "@/pages/Download/Download";
import { Renew } from "@/pages/Renew/Renew";
import { Explorer } from "@/pages/Explorer/Explorer";
import { Feed } from "@/pages/Feed/Feed";
import { Authorizations } from "@/pages/Authorizations/Authorizations";
import { Accounts } from "@/pages/Accounts/Accounts";
import { Ops } from "@/pages/Ops/Ops";
import { Hop } from "@/pages/Hop/Hop";
import { restoreWalletConnection } from "@/state/wallet.state";
// Scans uploads from connect, before the Live Feed page is ever opened.
import "@/state/feed.state";

export default function App() {
  useEffect(() => {
    restoreWalletConnection();
  }, []);
  return (
    <Subscribe>
      <div className="min-h-screen flex flex-col">
        <Header />
        <main className="flex-1 container mx-auto px-4 py-6 max-w-7xl">
          <Routes>
            <Route path="/" element={<Dashboard />} />
            <Route path="/upload" element={<Upload />} />
            <Route path="/download" element={<Download />} />
            <Route path="/renew" element={<Renew />} />
            <Route path="/explorer" element={<Explorer />} />
            <Route path="/feed" element={<Feed />} />
            <Route path="/authorizations" element={<Authorizations />} />
            <Route path="/accounts" element={<Accounts />} />
            <Route path="/hop" element={<Hop />} />
            <Route path="/ops" element={<Ops />} />
            <Route path="*" element={<Navigate to="/" replace />} />
          </Routes>
        </main>
      </div>
    </Subscribe>
  );
}
