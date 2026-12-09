<script lang="ts" module>
	import type { HTMLAnchorAttributes, HTMLButtonAttributes } from 'svelte/elements';
	import { tv, type VariantProps } from 'tailwind-variants';

	/** Mirrors the `.btn` look in app.css (44 px touch target, 5 px corners, a 2 px border and a hard shadow the button moves into on hover) so pages can move over one by one. */
	export const buttonVariants = tv({
		base: 'inline-flex shrink-0 cursor-pointer items-center justify-center gap-2 rounded-sm border-2 font-sans font-bold whitespace-nowrap no-underline transition-[translate,box-shadow,color] duration-100 outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring motion-reduce:transition-none disabled:pointer-events-none disabled:opacity-50 aria-disabled:pointer-events-none aria-disabled:opacity-50',
		variants: {
			variant: {
				default:
					'border-border-strong bg-surface text-foreground hover:text-strong shadow-hard hover:translate-x-[var(--shadow-x)] hover:translate-y-[var(--shadow-y)] hover:shadow-none',
				primary:
					'border-accent-border bg-accent text-on-accent hover:text-on-accent shadow-hard hover:translate-x-[var(--shadow-x)] hover:translate-y-[var(--shadow-y)] hover:shadow-none',
				danger:
					'border-border-strong bg-surface text-danger hover:text-danger shadow-hard hover:translate-x-[var(--shadow-x)] hover:translate-y-[var(--shadow-y)] hover:shadow-none',
				ghost: 'border-transparent bg-transparent font-semibold text-foreground hover:text-strong',
				/** Inline text action (the old `.linkish`): no box, no touch-target padding. */
				link: 'border-0 bg-transparent font-normal text-muted hover:text-strong'
			},
			size: {
				default: 'min-h-11 px-[18px] text-[15px]',
				small: 'min-h-8 px-2.5 text-[13px]'
			}
		},
		compoundVariants: [
			{ variant: 'link', class: 'min-h-0 px-0 text-[length:inherit]' },
			/* A small raised button sits on a 2 px shadow, like `.btn.small` (app.css). */
			{
				variant: ['default', 'primary', 'danger'],
				size: 'small',
				class: 'shadow-[2px_2px_0_0_var(--line-strong)] [--shadow-x:2px] [--shadow-y:2px]'
			}
		],
		defaultVariants: { variant: 'default', size: 'default' }
	});

	export type ButtonVariant = VariantProps<typeof buttonVariants>['variant'];
	export type ButtonSize = VariantProps<typeof buttonVariants>['size'];

	export type ButtonProps = (HTMLButtonAttributes & HTMLAnchorAttributes) & {
		variant?: ButtonVariant;
		size?: ButtonSize;
		ref?: HTMLElement | null;
	};
</script>

<script lang="ts">
	import { cn } from '#lib/utils.js';

	let {
		class: className,
		variant = 'default',
		size = 'default',
		ref = $bindable(null),
		href = undefined,
		type = 'button',
		disabled,
		children,
		...rest
	}: ButtonProps = $props();
</script>

{#if href}
	<a
		bind:this={ref}
		data-slot="button"
		class={cn(buttonVariants({ variant, size }), className)}
		href={disabled ? undefined : href}
		aria-disabled={disabled}
		role={disabled ? 'link' : undefined}
		tabindex={disabled ? -1 : undefined}
		{...rest}
	>
		{@render children?.()}
	</a>
{:else}
	<button
		bind:this={ref}
		data-slot="button"
		class={cn(buttonVariants({ variant, size }), className)}
		{type}
		{disabled}
		{...rest}
	>
		{@render children?.()}
	</button>
{/if}
