import { describe, expect, it } from 'vitest';
import { App } from './App';

describe('App', () => {
  it('renders the application heading', () => {
    const element = App();
    expect(element.props.children[0].props.children).toBe('PR Monitor');
  });
});
