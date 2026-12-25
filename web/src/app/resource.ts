import { linkedSignal, type Resource } from '@angular/core';

/** The resource's value, undefined while it has none; `value()` itself throws after a failed load. */
export function valueOf<T>(resource: Resource<T>): T | undefined {
  return resource.hasValue() ? resource.value() : undefined;
}

/**
 * Like `valueOf`, but keeps the last value while there is none, e.g. without a connection. Only
 * for the same `key`.
 */
export function lastValueOf<T>(resource: Resource<T>, key: () => unknown = () => undefined) {
  return linkedSignal<{ key: unknown; value: T | undefined }, T | undefined>({
    source: () => ({ key: key(), value: valueOf(resource) }),
    computation: ({ key, value }, last) =>
      value ?? (last?.source.key === key ? last?.value : undefined),
  }).asReadonly();
}
