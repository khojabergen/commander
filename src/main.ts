import "@fontsource/ibm-plex-mono/400.css";
import "@fontsource/ibm-plex-mono/500.css";
import "@fontsource/ibm-plex-sans/400.css";
import "@fontsource/ibm-plex-sans/500.css";
import "@fontsource/ibm-plex-sans/600.css";
import { createPinia } from "pinia";
import { createApp } from "vue";
import App from "./App.vue";
import "./styles/tailwind.css";
import "./styles/app.scss";

document.fonts
  .load('13px "IBM Plex Mono"')
  .catch(() => {})
  .finally(() => createApp(App).use(createPinia()).mount("#app"));
