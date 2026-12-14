<script lang="ts">
	import HandPalmFill from '~icons/ph/hand-palm-fill';
</script>

<span aria-hidden="true"><HandPalmFill /></span>

<style>
	span {
		display: inline-flex;
		flex: none;
		animation: breathe 2s ease-in-out var(--pulse);
	}

	@keyframes breathe {
		50% { opacity: 0.65; }
	}
</style>
