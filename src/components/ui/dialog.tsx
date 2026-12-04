import * as React from "react"
import { cn } from "cn"
import { Dialog as DialogPrimitive } from "radix-ui"

import { Button } from "@/components/ui/button"
import { XIcon } from "lucide-react"
import { EdgeGlass } from "../scroll-edge"
import { bindDialogViewport, bindFlyoutEdges, bindFlyoutSwipe } from "./dialog-flyout"

function Dialog({
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Root>) {
  return <DialogPrimitive.Root data-slot="dialog" {...props} />
}

function DialogTrigger({
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Trigger>) {
  return <DialogPrimitive.Trigger data-slot="dialog-trigger" {...props} />
}

function DialogPortal({
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Portal>) {
  return <DialogPrimitive.Portal data-slot="dialog-portal" {...props} />
}

function DialogClose({
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Close>) {
  return <DialogPrimitive.Close data-slot="dialog-close" {...props} />
}

function DialogOverlay({
  className,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Overlay>) {
  return (
    <DialogPrimitive.Overlay
      data-slot="dialog-overlay"
      className={cn(
        "dialog-overlay fixed inset-0 z-50",
        className
      )}
      {...props}
    />
  )
}

function DialogContent({
  className,
  children,
  showCloseButton = true,
  dismissOnOutside = true,
  pinned,
  returnFocusRef,
  onOpenAutoFocus,
  onCloseAutoFocus,
  onInteractOutside,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Content> & {
  showCloseButton?: boolean
  dismissOnOutside?: boolean
  pinned?: { header: React.ReactNode; footer: React.ReactNode }
  returnFocusRef?: React.RefObject<HTMLElement | null>
}) {
  const opener = React.useRef<HTMLElement | null>(null)
  const swipeClose = React.useRef<HTMLButtonElement>(null)
  const pinEdges = pinned !== undefined
  const bindPanel = React.useCallback((panel: HTMLDivElement | null) => {
    if (!panel) return
    const stopEdges = pinEdges ? bindFlyoutEdges(panel) : undefined
    const stopSwipe = dismissOnOutside && showCloseButton ? bindFlyoutSwipe(panel, () => swipeClose.current?.click()) : undefined
    return () => { stopEdges?.(); stopSwipe?.() }
  }, [dismissOnOutside, showCloseButton, pinEdges])
  const close = showCloseButton && (
    <DialogPrimitive.Close data-slot="dialog-close" asChild>
      <Button ref={swipeClose} variant="ghost" className="absolute top-3 right-3" size="icon-sm">
        <XIcon />
        <span className="sr-only">Close</span>
      </Button>
    </DialogPrimitive.Close>
  )
  return (
    <DialogPortal>
      <DialogOverlay />
      <div ref={bindDialogViewport} data-slot="dialog-positioner" className="dialog-positioner pointer-events-none fixed inset-0 z-50 grid place-items-center p-4">
        <DialogPrimitive.Content
          ref={bindPanel}
          data-slot="dialog-content"
          className={cn(
            "dialog-panel pointer-events-auto relative grid w-full min-w-0 gap-5 overflow-y-auto overscroll-contain rounded-2xl bg-popover p-6 text-sm text-popover-foreground outline-none sm:max-w-sm",
            className
          )}
          {...props}
          data-pinned-layout={pinEdges || undefined}
          data-swipe-dismissible={(dismissOnOutside && showCloseButton) || undefined}
          onInteractOutside={event => {
            onInteractOutside?.(event)
            if (!dismissOnOutside) event.preventDefault()
          }}
          onOpenAutoFocus={event => {
            opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null
            onOpenAutoFocus?.(event)
          }}
          onCloseAutoFocus={event => {
            onCloseAutoFocus?.(event)
            const target = returnFocusRef?.current ?? opener.current
            if (!event.defaultPrevented && target?.isConnected && !target.matches(':disabled')) {
              event.preventDefault()
              target.focus({ preventScroll: true })
            }
          }}
        >
          {pinned ? <div className="dialog-pinned-flow">
            <div className="dialog-pinned-header"><EdgeGlass />{pinned.header}</div>
            <div className="dialog-pinned-body">{children}</div>
            <div className="dialog-pinned-footer"><EdgeGlass direction="up" />{pinned.footer}</div>
            {close}
          </div> : <>{children}{close}</>}
        </DialogPrimitive.Content>
      </div>
    </DialogPortal>
  )
}

function DialogHeader({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="dialog-header"
      className={cn("flex flex-col gap-2 pr-8", className)}
      {...props}
    />
  )
}

function DialogFooter({
  className,
  showCloseButton = false,
  children,
  ...props
}: React.ComponentProps<"div"> & {
  showCloseButton?: boolean
}) {
  return (
    <div
      data-slot="dialog-footer"
      className={cn(
        "flex flex-wrap justify-end gap-2 pt-1",
        className
      )}
      {...props}
    >
      {children}
      {showCloseButton && (
        <DialogPrimitive.Close asChild>
          <Button variant="outline">Close</Button>
        </DialogPrimitive.Close>
      )}
    </div>
  )
}

function DialogTitle({
  className,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Title>) {
  return (
    <DialogPrimitive.Title
      data-slot="dialog-title"
      className={cn(
        "font-heading text-base leading-none font-medium",
        className
      )}
      {...props}
    />
  )
}

function DialogDescription({
  className,
  ...props
}: React.ComponentProps<typeof DialogPrimitive.Description>) {
  return (
    <DialogPrimitive.Description
      data-slot="dialog-description"
      className={cn(
        "text-sm text-muted-foreground *:[a]:underline *:[a]:underline-offset-3 *:[a]:hover:text-foreground",
        className
      )}
      {...props}
    />
  )
}

export {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogOverlay,
  DialogPortal,
  DialogTitle,
  DialogTrigger,
}
