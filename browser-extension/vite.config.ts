import {defineConfig, PluginOption} from "vite";
import react from "@vitejs/plugin-react";
import webExtension from "@samrum/vite-plugin-web-extension";
import path from "path";
import { getManifest } from "./src/manifest/manifest";
import {getExtensionBrowserTarget, isFirefox} from "./src/utils/ExtensionInfo";
import EnvironmentPlugin from "vite-plugin-environment";
// https://vitejs.dev/config/
export default defineConfig(() => {
  return {
    build:{
      outDir:`dist/${getExtensionBrowserTarget()}`
    },
    resolve: {
      alias: {
        "~": path.resolve(__dirname, "./src"),
      },
    },
    plugins: [
      react(),
      EnvironmentPlugin(['EXTENSION_TARGET']),
      // set for the Chrome Web Store, which refuses downloads from YouTube
      EnvironmentPlugin({EXTENSION_STORE: ''}),
      webExtension({
        manifest: getManifest(),
      }) as PluginOption,
    ],
  };
});
