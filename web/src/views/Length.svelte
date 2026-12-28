<script>
  // How long something takes; 0 leaves it open.
  let { value = $bindable(0), onchange } = $props();
  const choices = [15, 30, 45, 60, 90, 120, 180, 240];
  const text = (m) => (m < 60 || m % 30 ? `${m} min` : `${m / 60} h`);

  function picked(event) {
    value = +event.currentTarget.value;
    onchange?.(value);
  }
</script>

<select class="length" aria-label="Length" {value} onchange={picked}>
  <option value={0}>length</option>
  {#each value && !choices.includes(value) ? [...choices, value] : choices as m (m)}<option value={m}>{text(m)}</option>{/each}
</select>
