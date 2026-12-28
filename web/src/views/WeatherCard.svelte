<script>
  import { Droplets, MapPin, Search, Sunrise, Sunset, Wind } from '@lucide/svelte';
  import { api } from '../lib/api.svelte.js';
  import { cache } from '../lib/cache.svelte.js';
  import { format } from '../lib/dates.js';
  import * as prefs from '../lib/prefs.js';
  import { degrees, sky } from '../lib/weather.js';

  let { refresh } = $props();

  const weather = $derived(cache.weather);
  let problem = $state('');
  let editing = $state(false);
  let typed = $state('');
  let places = $state(null);

  async function load() {
    try {
      cache.weather = (await api('GET', 'weather')) ?? false;
      problem = '';
    } catch (error) {
      problem = error.message;
    }
  }
  $effect(() => {
    refresh;
    load();
  });

  async function search(event) {
    event.preventDefault();
    if (typed.trim().length < 2) return;
    places = await api('GET', `weather/places?q=${encodeURIComponent(typed.trim())}`);
  }

  async function pick(p) {
    await prefs.set('weather', { place: p.place, lat: p.lat, lon: p.lon });
    places = null;
    typed = '';
    editing = false;
    cache.weather = null;
    await load();
  }

  const today = $derived(weather?.days?.[0]);
</script>

<section class="card weather">
  {#if weather && !editing}
    {@const Now = sky(weather.code, weather.day !== 0).icon}
    <div class="line">
      <h2>Weather</h2>
      <button class="quiet small row-end" onclick={() => (editing = true)}><MapPin size={14} />{weather.place}</button>
    </div>
    <div class="now">
      <Now size={44} strokeWidth={1.5} />
      <span class="temp">{degrees(weather.temp)}</span>
      <span class="what">
        <strong>{sky(weather.code).label}</strong>
        <span class="muted">feels {degrees(weather.feels)}</span>
      </span>
    </div>
    {#if today}
      <p class="muted facts">
        <span>↑ {degrees(today.max)} ↓ {degrees(today.min)}</span>
        <span><Droplets size={14} />{today.chance ?? 0}%{today.rain ? ` · ${today.rain} mm` : ''}</span>
        <span><Wind size={14} />{Math.round(weather.wind)} m/s</span>
        <span><Sunrise size={14} />{today.sunrise?.slice(11)}</span>
        <span><Sunset size={14} />{today.sunset?.slice(11)}</span>
      </p>
    {/if}
    <ol class="hours">
      {#each weather.hours.slice(0, 12) as hour (hour.time)}
        {@const Icon = sky(hour.code).icon}
        <li>
          <span class="muted">{hour.time.slice(11, 13)}</span>
          <Icon size={20} />
          <strong>{degrees(hour.temp)}</strong>
          <small class="muted">{hour.chance ? `${hour.chance}%` : ' '}</small>
        </li>
      {/each}
    </ol>
    <ul class="days">
      {#each weather.days.slice(1, 5) as day (day.day)}
        {@const Icon = sky(day.code).icon}
        <li class="line">
          <span class="when">{format(day.day, { weekday: 'long' })}</span>
          <Icon size={18} />
          <span class="muted rain">{day.chance ? `${day.chance}%` : ''}</span>
          <span class="range">{degrees(day.max)} <span class="muted">{degrees(day.min)}</span></span>
        </li>
      {/each}
    </ul>
  {:else}
    <h2>Weather</h2>
    {#if weather === null && !problem}
      <p class="muted">Loading…</p>
    {:else}
      <form class="row" onsubmit={search}>
        <input bind:value={typed} placeholder="Your town" aria-label="Your town" />
        <button><Search size={16} />Find</button>
      </form>
      <p class="muted">From Open-Meteo. The place is sent there to get the forecast.</p>
    {/if}
    {#if places}
      <ul>
        {#each places as p, i (i)}
          <li><button class="text" onclick={() => pick(p)}>{p.place}<span class="muted">&nbsp;· {[p.region, p.country].filter(Boolean).join(', ')}</span></button></li>
        {:else}
          <li class="muted">No place of that name.</li>
        {/each}
      </ul>
    {/if}
    {#if editing}<button class="quiet" onclick={() => (editing = false)}>Cancel</button>{/if}
  {/if}
  {#if problem}<p class="error" role="alert">{problem}</p>{/if}
</section>

<style>
  h2 {
    margin: 0;
  }
  .now {
    display: flex;
    align-items: center;
    gap: 1rem;
    margin: 0.5rem 0;
  }
  .temp {
    font-size: 2.6rem;
    font-weight: 600;
    line-height: 1.1;
    font-variant-numeric: tabular-nums;
  }
  .what {
    display: grid;
  }
  .facts {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem 1rem;
  }
  .facts span {
    display: inline-flex;
    align-items: center;
    gap: 0.3rem;
    white-space: nowrap;
  }
  .hours {
    display: flex;
    gap: 0.25rem;
    margin: 0.75rem 0;
    padding: 0 0 0.25rem;
    overflow-x: auto;
    list-style: none;
  }
  .hours li {
    flex: 0 0 3rem;
    display: grid;
    justify-items: center;
    gap: 0.2rem;
    border: 0;
    padding: 0;
    font-size: 0.85rem;
  }
  .days .when {
    flex: 1;
  }
  .days .rain {
    width: 2.75rem;
    text-align: right;
  }
  .days .range {
    width: 4.5rem;
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
</style>
