import React from 'react';

export function writeScrollEdges(scroller: HTMLElement, surface: HTMLElement) {
  surface.toggleAttribute('data-scrolled', scroller.scrollTop > 2);
  surface.toggleAttribute('data-scroll-ahead', scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop > 2);
}

export function useScrollEdges(owner: React.RefObject<HTMLElement | null>) {
  return React.useCallback((scroller: HTMLElement | null) => {
    const surface = owner.current ?? scroller?.parentElement;
    if (!scroller || !surface) return;
    const update = () => writeScrollEdges(scroller, surface);
    const observer = new ResizeObserver(update);
    observer.observe(scroller);
    if (scroller.firstElementChild) observer.observe(scroller.firstElementChild);
    scroller.addEventListener('scroll', update, { passive: true });
    update();
    return () => {
      observer.disconnect();
      scroller.removeEventListener('scroll', update);
      surface.removeAttribute('data-scrolled');
      surface.removeAttribute('data-scroll-ahead');
    };
  }, [owner]);
}

export function EdgeGlass({ direction = 'down' }: { direction?: 'down' | 'up' }) {
  return <span className={`edge-glass edge-glass--${direction}`} aria-hidden="true"><i/><i/><i/></span>;
}
