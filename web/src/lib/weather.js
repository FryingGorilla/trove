import { Cloud, CloudDrizzle, CloudFog, CloudLightning, CloudMoon, CloudRain, CloudSnow, CloudSun, Moon, Sun } from '@lucide/svelte';

// The weather codes of Open-Meteo (WMO 4677).
export function sky(code, day = true) {
  if (code === 0) return { label: 'Clear', icon: day ? Sun : Moon };
  if (code <= 2) return { label: 'Partly cloudy', icon: day ? CloudSun : CloudMoon };
  if (code === 3) return { label: 'Cloudy', icon: Cloud };
  if (code <= 48) return { label: 'Fog', icon: CloudFog };
  if (code <= 57) return { label: 'Drizzle', icon: CloudDrizzle };
  if (code <= 67) return { label: 'Rain', icon: CloudRain };
  if (code <= 77) return { label: 'Snow', icon: CloudSnow };
  if (code <= 82) return { label: 'Showers', icon: CloudRain };
  if (code <= 86) return { label: 'Snow showers', icon: CloudSnow };
  return { label: 'Thunderstorm', icon: CloudLightning };
}

export const degrees = (t) => (t === null || t === undefined ? '–' : `${Math.round(t)}°`);
