import type { Resource } from '@angular/core';

/** The resource's value, undefined while it has none; `value()` itself throws after a failed load. */
export function valueOf<T>(resource: Resource<T>): T | undefined {
  return resource.hasValue() ? resource.value() : undefined;
}
