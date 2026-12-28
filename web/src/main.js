import { mount } from 'svelte';
import App from './App.svelte';
import { report } from './lib/api.svelte.js';
import './app.css';

addEventListener('error', (e) => report(`${e.message} (${e.filename}:${e.lineno})`));
addEventListener('unhandledrejection', (e) => {
  const { message, stack } = e.reason ?? {};
  // Firefox leaves the message out of the stack.
  if (message !== 'signed out') report(stack ? (stack.includes(message) ? stack : `${message}\n${stack}`) : e.reason);
});

mount(App, { target: document.getElementById('app') });
