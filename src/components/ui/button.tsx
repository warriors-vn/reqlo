import * as React from "react";
import { buttonVariants, type ButtonVariantProps } from "@/components/ui/button-variants";
import { cn } from "@/lib/utils";

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement>, ButtonVariantProps {}

export const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, type = "button", ...props }, ref) => (
    <button
      ref={ref}
      type={type}
      className={cn(buttonVariants({ variant, size }), className)}
      {...props}
    />
  ),
);
Button.displayName = "Button";

export interface IconButtonProps extends Omit<ButtonProps, "size" | "children"> {
  /** Required: an icon-only button has no other accessible name. */
  "aria-label": string;
  icon: React.ReactNode;
  size?: "icon" | "icon-sm" | "icon-xs";
}

/**
 * Icon-only button. Defaults to the ghost look used in toolbars; pass
 * variant="ghost-destructive" for remove/delete icons. The aria-label doubles
 * as the tooltip unless a title is given.
 */
export const IconButton = React.forwardRef<HTMLButtonElement, IconButtonProps>(
  ({ icon, variant = "ghost", size = "icon", title, ...props }, ref) => (
    <Button ref={ref} variant={variant} size={size} title={title ?? props["aria-label"]} {...props}>
      {icon}
    </Button>
  ),
);
IconButton.displayName = "IconButton";
